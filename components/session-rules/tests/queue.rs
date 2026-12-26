//! What holds a queue, in which order, and who may pass what.

use matrix_session_rules::Status;
use matrix_session_rules::queue::{
    Admission, Decision, Drain, Edit, Editing, Gate, Placement, Queue, Wake, drain, interrupts,
    place, return_position, uncertain, wakes_for_notice,
};
use proptest::prelude::*;

const OPEN: Gate = Gate {
    status: Status::Running,
    free: true,
    trashed: false,
    delivery_hold: false,
    clearing: false,
    moving: false,
    fork_staging: false,
    unread: false,
};

const ONE: Queue = Queue {
    paused: false,
    held: false,
    empty: false,
    editing: Editing::Nothing,
    awaits_target: false,
    head_requested: false,
};

fn decide(gate: Gate, queue: Queue, by: Drain) -> Decision {
    drain(gate, queue, by, by.requested(), || true, || false)
}

#[test]
fn the_first_reason_in_order_is_reported() {
    let paused = Queue {
        paused: true,
        editing: Editing::Head,
        head_requested: true,
        ..ONE
    };
    let trashed = Gate {
        trashed: true,
        status: Status::Busy,
        ..OPEN
    };
    let automatic = Drain::Automatic;
    assert_eq!(decide(trashed, paused, automatic), Decision::Trashed);
    let busy = Gate {
        status: Status::Busy,
        ..OPEN
    };
    assert_eq!(decide(busy, paused, automatic), Decision::NotReady);
    assert_eq!(decide(OPEN, paused, automatic), Decision::Paused);
    let editing = Queue {
        paused: false,
        ..paused
    };
    let empty = Queue {
        empty: true,
        ..editing
    };
    assert_eq!(decide(OPEN, empty, automatic), Decision::Empty);
    assert_eq!(
        drain(OPEN, editing, automatic, false, || false, || true),
        Decision::ContextHold
    );
    assert_eq!(decide(OPEN, editing, automatic), Decision::Editing);
    let waiting = Queue {
        editing: Editing::Draft,
        ..editing
    };
    assert_eq!(decide(OPEN, waiting, automatic), Decision::AwaitsRetry);
    assert_eq!(
        drain(OPEN, ONE, automatic, false, || true, || true),
        Decision::Reserved
    );
    assert_eq!(decide(OPEN, ONE, automatic), Decision::Dispatch);
}

#[test]
fn a_repeated_request_sends_only_the_row_it_was_for() {
    let repeat = Drain::RepeatedRequest;
    assert_eq!(decide(OPEN, ONE, repeat), Decision::NotRequested);
    let mut held = Queue {
        head_requested: true,
        paused: true,
        ..ONE
    };
    assert_eq!(decide(OPEN, held, repeat), Decision::Dispatch);
    held.editing = Editing::Head;
    assert_eq!(decide(OPEN, held, repeat), Decision::Editing);
    assert_eq!(decide(OPEN, held, Drain::Requested), Decision::Dispatch);
    held.editing = Editing::Row;
    assert_eq!(decide(OPEN, held, repeat), Decision::Dispatch);
}

#[test]
fn a_notice_wakes_only_what_stopped_by_itself() {
    let exited = Gate {
        status: Status::Exited,
        ..OPEN
    };
    let wakes = |gate, queue| wakes_for_notice(gate, queue, false, || true);
    assert_eq!(wakes(exited, ONE), Wake::Now);
    assert_eq!(wakes(OPEN, ONE), Wake::No);
    assert_eq!(wakes_for_notice(exited, ONE, true, || true), Wake::No);
    assert_eq!(wakes_for_notice(exited, ONE, false, || false), Wake::No);
    let editing = Queue {
        editing: Editing::Draft,
        ..ONE
    };
    assert_eq!(wakes(exited, editing), Wake::No);
}

#[test]
fn a_notice_waits_for_the_operation_that_owns_the_conversation() {
    let exited = Gate {
        status: Status::Exited,
        ..OPEN
    };
    let clearing = Gate {
        clearing: true,
        ..exited
    };
    let moving = Gate {
        moving: true,
        ..exited
    };
    let staging = Gate {
        fork_staging: true,
        ..exited
    };
    let unread = Gate {
        unread: true,
        ..exited
    };
    for gate in [clearing, moving, staging, unread] {
        let wake = |closing, leads| wakes_for_notice(gate, ONE, closing, || leads);
        assert_eq!(wake(false, true), Wake::Later);
        assert_eq!(wake(false, false), Wake::No, "it would not have led");
        assert_eq!(wake(true, true), Wake::No);
    }
}

#[test]
fn an_interrupt_needs_its_own_hold() {
    let held = Gate {
        delivery_hold: true,
        ..OPEN
    };
    assert!(interrupts(held, true, || true));
    assert!(!interrupts(held, false, || true));
    assert!(!interrupts(held, true, || false));
    let exited = Gate {
        status: Status::Exited,
        ..held
    };
    let trashed = Gate {
        trashed: true,
        ..held
    };
    assert!(!interrupts(exited, true, || true));
    assert!(!interrupts(trashed, true, || true));
}

#[test]
fn a_prompt_that_may_have_arrived_is_not_sent_by_a_restart() {
    assert!(uncertain(true, false));
    assert!(!uncertain(false, false), "it provably never left");
    assert!(!uncertain(true, true), "its own ledger settles it");
}

#[test]
fn a_change_respects_what_it_always_did() {
    let table = |edit: Edit| {
        let respects = edit.respects();
        (respects.trash, respects.returning, respects.steered)
    };
    assert_eq!(table(Edit::Rewrite), (true, true, true));
    assert_eq!(table(Edit::Withdraw), (false, false, true));
    assert_eq!(table(Edit::Cancel), (false, true, true));
}

fn gate() -> impl Strategy<Value = Gate> {
    let status = prop_oneof![
        Just(Status::Starting),
        Just(Status::Running),
        Just(Status::Busy),
        Just(Status::Exited),
        Just(Status::Crashed),
        Just(Status::Interrupted),
    ];
    // Holds are rare, so that both answers are common.
    let rare = || proptest::bool::weighted(0.1);
    (
        status,
        proptest::bool::weighted(0.8),
        rare(),
        rare(),
        rare(),
        rare(),
        rare(),
        rare(),
    )
        .prop_map(
            |(status, free, trashed, delivery_hold, clearing, moving, fork_staging, unread)| Gate {
                status,
                free,
                trashed,
                delivery_hold,
                clearing,
                moving,
                fork_staging,
                unread,
            },
        )
}

fn queue() -> impl Strategy<Value = Queue> {
    let editing = prop_oneof![
        Just(Editing::Nothing),
        Just(Editing::Draft),
        Just(Editing::Head),
        Just(Editing::Row),
    ];
    (any::<[bool; 5]>(), editing).prop_map(|(flags, editing)| {
        let [paused, held, empty, awaits_target, head_requested] = flags;
        Queue {
            paused: paused || held,
            held,
            empty,
            editing,
            awaits_target,
            head_requested,
        }
    })
}

proptest! {
    /// Nothing leaves while another prompt is out, from a trashed session, or
    /// into a stopped worker unless the caller may start one.
    #[test]
    fn a_drain_sends_only_from_a_ready_session(
        gate in gate(), queue in queue(), revive: bool, context: bool, reserved: bool,
    ) {
        let unasked = [Drain::Automatic, Drain::WorkerBack, Drain::SlowRetry];
        for by in unasked.into_iter().chain([Drain::Retry, Drain::Requested, Drain::RepeatedRequest]) {
            let decision = drain(gate, queue, by, revive, || context, || reserved);
            if decision == Decision::Dispatch {
                prop_assert!(gate.free && !gate.trashed && !gate.delivery_hold);
                prop_assert!(!gate.clearing && !gate.moving && !gate.fork_staging && !gate.unread);
                prop_assert!(gate.status == Status::Running || (revive && gate.status.stopped()));
                prop_assert!(context && !reserved && !queue.empty);
                prop_assert!(by.requested() || !queue.paused);
                prop_assert!(
                    !by.automatic() || !(queue.awaits_target || queue.head_requested)
                );
            }
        }
    }

    /// What an automatic drain may send, a request may send as well.
    #[test]
    fn a_request_passes_whatever_an_automatic_drain_passes(
        gate in gate(), queue in queue(), revive: bool,
    ) {
        let send = |by| drain(gate, queue, by, revive, || true, || false) == Decision::Dispatch;
        prop_assert!(!send(Drain::Automatic) || (send(Drain::Retry) && send(Drain::Requested)));
    }

    /// A new prompt never overtakes a queued one, and never goes out when the
    /// head of a queue could not.
    #[test]
    fn a_new_prompt_overtakes_nothing(
        gate in gate(), queue in queue(), wired: bool, front: bool, forced: bool, context: bool,
    ) {
        let admission = Admission { wired, front, forced };
        let placed = place(gate, queue, admission, || context);
        if placed == Placement::Direct {
            prop_assert!(queue.empty && wired && context && gate.ready(true));
            prop_assert!(forced || !queue.paused);
        } else {
            prop_assert_eq!(placed == Placement::Front, front);
        }
    }

    #[test]
    fn a_returned_prompt_yields_only_to_a_request(head_requested: bool) {
        prop_assert_eq!(return_position(head_requested) == 1, head_requested);
    }
}
