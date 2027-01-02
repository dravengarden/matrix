//! From the decision to the last byte.
#![allow(clippy::disallowed_methods)]
mod common;
use std::pin::pin;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use account_authority::{
    Answer, Authority, By, Failed, Lease, Login, Owner, Reason, Reported, Sent, Stage,
};
use common::*;

fn refused(sent: &Sent) -> &Reason {
    match sent {
        Sent::NotWritten(refusal) => &refusal.why,
        other => panic!("{other:?}"),
    }
}

fn lease(world: &World) -> Lease<Kept, Time> {
    world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap()
}

fn write(lease: Lease<Kept, Time>, wire: &mut Wire) -> Sent {
    finish(lease.send(wire, b"frame", || Some(())))
}

fn stage(world: &World) -> Option<Stage> {
    let state = world.state();
    state.sessions["s"].start.as_ref().map(|it| it.stage)
}

/// Stops every save until the returned sender says to go on.
fn stop_saves(world: &World) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (at, reached) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    *world.kept.during.lock().unwrap() = Some(Box::new(move || {
        at.send(()).unwrap();
        wait.lock().unwrap().recv().unwrap();
    }));
    (reached, go)
}

/// A start that is already in a queue comes again after its worker ended. It
/// must not start a second one.
#[test]
fn a_repeated_start_never_starts_a_second_worker() {
    let mut world = World::new();
    let first = start("s", 1);
    assert_eq!(world.send(&first), Ok(Sent::Written));
    let repeated = |world: &World| world.ask(&first).unwrap_err().why == Reason::Repeated;
    assert!(repeated(&world), "while it is open");
    world.tell(&first, Reported::Began);
    assert!(repeated(&world), "while it runs");
    world.tell(&first, Reported::Ended);
    world.time.pass(MINUTE);
    assert!(repeated(&world), "after it ended");
    world.crash();
    world.time.pass(MINUTE);
    assert!(repeated(&world), "after a restart");
    // A new one is looked at again, with every rule.
    world.accounts.hold(ACCOUNT, "look").unwrap();
    let next = world.ask(&start("s", 2)).unwrap_err();
    assert_eq!(
        next.why,
        Reason::Held {
            hold: "look".into()
        }
    );
}

#[test]
fn a_second_start_waits_while_the_first_is_open() {
    let world = World::new();
    let first = start("s", 1);
    world.send(&first).unwrap();
    world.time.pass(MINUTE);
    assert_eq!(world.ask(&start("s", 2)).unwrap_err().why, Reason::Open);
    world.tell(&first, Reported::NotWritten);
    assert_eq!(world.send(&start("s", 2)), Ok(Sent::Written));
}

#[test]
fn a_late_answer_never_settles_a_later_start() {
    let world = World::new();
    let first = start("s", 1);
    world.send(&first).unwrap();
    world.tell(&first, Reported::Ended);
    world.time.pass(MINUTE);
    let second = start("s", 2);
    world.send(&second).unwrap();
    let before = world.state();
    for what in [
        Reported::Began,
        Reported::NotWritten,
        Reported::Ended,
        Reported::Failed,
        Reported::Unclear,
    ] {
        assert_eq!(world.tell(&first, what), Answer::NoMatch);
        // The right number with another name is not it either.
        let mut wrong = second.clone();
        wrong.id.clone_from(&first.id);
        assert_eq!(world.tell(&wrong, what), Answer::NoMatch);
    }
    assert_eq!(world.state(), before);
    assert_eq!(world.tell(&second, Reported::Began), Answer::Done);
}

#[test]
fn a_hold_after_the_admission_stops_the_first_byte() {
    let world = World::new();
    let lease = lease(&world);
    world.accounts.signal(ACCOUNT, signal("verify")).unwrap();
    let mut wire = Wire::default();
    let sent = write(lease, &mut wire);
    let hold = "verification".into();
    assert_eq!(refused(&sent), &Reason::Held { hold });
    assert_eq!(wire.polls, 0);
    // It is proven, so the session is free again.
    assert_eq!(stage(&world), None);
}

#[test]
fn everything_is_asked_again_before_each_try() {
    type Change = fn(&World);
    let changes: [(Change, Reason); 5] = [
        (
            |world| {
                world.accounts.logged_out(ACCOUNT, "machine").unwrap();
            },
            Reason::Login,
        ),
        (
            |world| {
                world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
                world.accounts.admission(ACCOUNT, Some(true)).unwrap();
            },
            Reason::Login,
        ),
        (
            |world| {
                world.accounts.admission(ACCOUNT, None).unwrap();
            },
            Reason::NotAdmitted { known: false },
        ),
        (|world| world.accounts.close().unwrap(), Reason::Closed),
        (|world| world.time.pass(10 * SECOND), Reason::Expired),
    ];
    for (change, why) in changes {
        let world = World::new();
        let lease = lease(&world);
        let mut wire = Wire::plan([Take::Pending]);
        let mut sending = Box::pin(lease.send(&mut wire, b"frame", || Some(())));
        assert!(sending.as_mut().poll(&mut context()).is_pending());
        change(&world);
        assert_eq!(refused(&finish(sending)), &why);
        assert!(wire.bytes.is_empty());
    }
}

#[test]
fn the_callers_own_look_comes_before_the_stream() {
    let world = World::new();
    let lease = lease(&world);
    let mut wire = Wire::default();
    let sent = finish(lease.send(&mut wire, b"frame", || None::<()>));
    assert_eq!(refused(&sent), &Reason::Caller);
    assert_eq!(wire.polls, 0);
}

#[test]
fn who_leaves_before_the_first_byte_gives_the_attempt_back() {
    let world = World::new();
    drop(lease(&world));
    assert_eq!(stage(&world), None);
}

#[test]
fn who_leaves_after_the_first_byte_leaves_it_unknown() {
    let world = World::new();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    {
        let mut sending = pin!(lease(&world).send(&mut wire, b"frame", || Some(())));
        assert!(sending.as_mut().poll(&mut context()).is_pending());
    }
    assert_eq!(stage(&world), Some(Stage::Unknown));
    world.time.pass(MINUTE);
    assert_eq!(world.ask(&start("s", 3)).unwrap_err().why, Reason::Open);
}

#[test]
fn an_error_of_the_stream_is_never_a_proof() {
    for plan in [
        vec![Take::Error],
        vec![Take::Bytes(0)],
        vec![Take::Bytes(1), Take::Error],
    ] {
        let world = World::new();
        let sent = write(lease(&world), &mut Wire::plan(plan));
        assert!(matches!(sent, Sent::Unknown(_)), "{sent:?}");
        assert_eq!(stage(&world), Some(Stage::Unknown));
    }
}

/// After the change has returned no byte leaves that was allowed before.
#[test]
fn a_change_cuts_a_write_that_does_not_end() {
    let world = World::new();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    let mut sending = Box::pin(lease(&world).send(&mut wire, b"frame", || Some(())));
    assert!(sending.as_mut().poll(&mut context()).is_pending());
    let began = Instant::now();
    world.accounts.hold(ACCOUNT, "stop").unwrap();
    assert!(began.elapsed() >= Duration::from_millis(60));
    let sent = finish(sending);
    assert!(matches!(sent, Sent::Unknown(_)), "{sent:?}");
    assert_eq!(wire.bytes, b"fr");
}

#[test]
fn a_change_waits_for_the_last_byte() {
    let mut slow = policy();
    slow.cut_ms = 60 * SECOND;
    let world = World::with(slow);
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    let mut sending = Box::pin(lease(&world).send(&mut wire, b"frame", || Some(())));
    assert!(sending.as_mut().poll(&mut context()).is_pending());
    let (done, wait) = mpsc::channel();
    let accounts = Arc::clone(&world.accounts);
    let change = thread::spawn(move || {
        accounts.hold(ACCOUNT, "stop").unwrap();
        done.send(()).unwrap();
    });
    let early = wait.recv_timeout(Duration::from_millis(100));
    assert!(early.is_err(), "the change did not wait");
    assert_eq!(finish(sending), Sent::Written);
    wait.recv_timeout(Duration::from_secs(20)).unwrap();
    change.join().unwrap();
}

/// A change is seen before it is stored, and the send waits for its end.
#[test]
fn nothing_leaves_while_a_change_is_being_stored() {
    let world = World::new();
    let lease = lease(&world);
    let (reached, go) = stop_saves(&world);
    let accounts = Arc::clone(&world.accounts);
    let change = thread::spawn(move || accounts.hold(ACCOUNT, "stop").unwrap());
    reached.recv().unwrap();
    let mut wire = Wire::default();
    let mut sending = Box::pin(lease.send(&mut wire, b"frame", || Some(())));
    assert!(sending.as_mut().poll(&mut context()).is_pending());
    go.send(()).unwrap();
    change.join().unwrap();
    let hold = "stop".into();
    assert_eq!(refused(&finish(sending)), &Reason::Held { hold });
    assert_eq!(wire.polls, 0);
}

#[test]
fn a_write_that_takes_too_long_is_unknown() {
    let world = World::new();
    let mut wire = Wire::plan([Take::Bytes(1), Take::Pending]);
    let mut sending = Box::pin(lease(&world).send(&mut wire, b"frame", || Some(())));
    assert!(sending.as_mut().poll(&mut context()).is_pending());
    world.time.pass(5 * SECOND);
    assert!(matches!(finish(sending), Sent::Unknown(_)));
    assert_eq!(wire.bytes, b"f");
}

#[test]
fn a_refusal_that_cannot_be_stored_closes_the_account_all_the_same() {
    for fault in [Fault::Before, Fault::After] {
        let mut world = World::new();
        let lease = lease(&world);
        world.kept.fault(fault);
        // The error is why its event is not acknowledged and comes again.
        let told = world.accounts.signal(ACCOUNT, signal("verify"));
        assert!(matches!(told, Err(Failed::NotStored(_))), "{told:?}");
        let sent = write(lease, &mut Wire::default());
        assert_eq!(refused(&sent), &Reason::NotStored);
        // It is stored before the next change, also without a second report.
        world.kept.fault(Fault::None);
        world.time.pass(MINUTE);
        let hold = "verification".into();
        let refusal = world.ask(&start("t", 2)).unwrap_err();
        assert_eq!(refusal.why, Reason::Held { hold });
        world.crash();
        assert_eq!(world.state().holds.len(), 1);
    }
}

#[test]
fn a_release_that_cannot_be_stored_releases_nothing() {
    for fault in [Fault::Before, Fault::After] {
        let world = World::new();
        world.accounts.hold(ACCOUNT, "stop").unwrap();
        let hold = world.state().holds[0].id;
        world.kept.fault(fault);
        assert!(world.accounts.release(ACCOUNT, hold, By::Person).is_err());
        assert_eq!(world.state().holds.len(), 1);
        world.kept.fault(Fault::None);
        world.time.pass(MINUTE);
        assert!(world.ask(&start("s", 1)).is_err());
        assert_eq!(world.kept.state().holds.len(), 1);
    }
}

#[test]
fn an_admission_that_may_not_be_stored_gives_no_lease() {
    for fault in [Fault::Before, Fault::After] {
        let world = World::new();
        world.kept.fault(fault);
        let refusal = world.ask(&start("s", 1)).unwrap_err();
        assert_eq!(refusal.why, Reason::NotStored);
    }
}

#[test]
fn what_was_leaving_at_a_crash_is_unknown_and_blocks_its_session() {
    let mut world = World::new();
    std::mem::forget(lease(&world));
    world.crash();
    world.time.pass(MINUTE);
    assert_eq!(stage(&world), Some(Stage::Unknown));
    assert_eq!(world.ask(&start("s", 2)).unwrap_err().why, Reason::Open);
}

/// After a crash at any point, before or after the save, the account is at
/// the last step or at the one before it. Nobody starts, and the step can be
/// told again.
#[test]
fn a_handover_can_stop_after_every_step() {
    let all = steps(carried());
    for stop in 0..all.len() {
        for (fault, goes_on) in [
            (Fault::Before, false),
            (Fault::After, false),
            // The process lives, and nobody starts before it has stored for
            // certain that the step was not taken.
            (Fault::After, true),
        ] {
            let mut world = World::empty(policy());
            for step in &all[..stop] {
                world.hand(1, step.clone()).unwrap();
            }
            world.kept.fault(fault);
            let told = world.hand(1, all[stop].clone());
            assert!(told.is_err());
            if goes_on {
                world.time.pass(MINUTE);
                assert!(world.ask(&start("s", 1)).is_err());
            }
            world.kept.fault(Fault::None);
            world.crash();
            world.time.pass(MINUTE);
            let stored = world.state();
            let taken = stop + usize::from(fault == Fault::After && !goes_on);
            assert_eq!(stored.steps, all[..taken]);
            assert_eq!(stored.owner == Owner::New, taken == all.len());
            if taken < all.len() {
                let refusal = world.ask(&start("s", 1)).unwrap_err();
                assert!(matches!(refusal.why, Reason::Owner { .. }));
            }
            for step in &all[stop..] {
                world.hand(1, step.clone()).unwrap();
            }
            world.accounts.admission(ACCOUNT, Some(true)).unwrap();
            world.time.pass(15 * SECOND);
            assert_eq!(world.send(&start("s", 1)), Ok(Sent::Written));
        }
    }
}

#[test]
fn a_state_that_cannot_be_read_opens_nothing_and_stays() {
    let good = serde_json::to_string(&World::new().kept.state()).unwrap();
    for text in [
        "{}".to_owned(),
        "not a state".to_owned(),
        good.replacen("account-authority/v1", "account-authority/v2", 1),
        good.replacen('{', "{\"more\":1,", 1),
        // As an earlier version would have written it.
        good.replacen("\"lost\":0,", "", 1),
    ] {
        let kept = Kept::default();
        kept.put(text.clone().into_bytes());
        let accounts = Authority::new(kept.clone(), Time::default());
        let opened = accounts.open(ACCOUNT, policy(), &[], None);
        assert!(matches!(opened, Err(Failed::Unreadable(_))), "{opened:?}");
        let refusal = accounts.admit(ACCOUNT, &start("s", 1)).unwrap_err();
        assert_eq!(refusal.why, Reason::NotOpen);
        assert_eq!(kept.text(), text.into_bytes());
    }
}

#[test]
fn one_account_does_not_wait_for_another() {
    let world = World::new();
    world.accounts.open("other", policy(), &[], None).unwrap();
    let lease = lease(&world);
    let (reached, go) = stop_saves(&world);
    let accounts = Arc::clone(&world.accounts);
    let slow = thread::spawn(move || accounts.recover("other").unwrap());
    reached.recv().unwrap();
    assert_eq!(write(lease, &mut Wire::default()), Sent::Written);
    go.send(()).unwrap();
    slow.join().unwrap();
}

/// Two starts never come closer than the gap, also if the first one waited
/// for its stream.
#[test]
fn the_gap_counts_from_the_first_byte() {
    let world = World::new();
    let lease = lease(&world);
    world.time.pass(9 * SECOND);
    let refusal = world.ask(&start("b", 2)).unwrap_err();
    assert_eq!(refusal.why, Reason::Leaving);
    assert_eq!(write(lease, &mut Wire::default()), Sent::Written);
    world.time.pass(14 * SECOND);
    let refusal = world.ask(&start("b", 2)).unwrap_err();
    assert_eq!(refusal.why, Reason::Pace);
    assert_eq!(refusal.again_ms, Some(SECOND));
    world.time.pass(SECOND);
    world.ask(&start("b", 2)).unwrap();
}

/// A question beside the sends, as the one for the limits: a hold comes before
/// it or after it, never between the look and the line.
#[test]
fn a_hold_never_comes_between_the_look_and_the_line() {
    let world = World::new();
    let accounts = Arc::clone(&world.accounts);
    let (told, held) = mpsc::channel();
    let sent = world.accounts.unheld(ACCOUNT, || {
        let holding = thread::spawn(move || {
            accounts.hold(ACCOUNT, "test").unwrap();
            told.send(()).unwrap();
        });
        let early = held.recv_timeout(Duration::from_millis(200)).is_ok();
        (holding, early)
    });
    let (holding, early) = sent.unwrap().expect("nothing holds it yet");
    assert!(!early, "the hold counted before the line");
    holding.join().unwrap();
    let sent = world.accounts.unheld(ACCOUNT, || unreachable!("held"));
    assert_eq!(sent.unwrap(), None);
    // Only the named one passes, and not another beside it.
    let named = |hold: &account_authority::Hold| hold.reason == "test";
    let past = || world.accounts.observe_past(ACCOUNT, named, |_| ()).unwrap();
    assert_eq!(past(), Some(()));
    world.accounts.hold(ACCOUNT, "other").unwrap();
    assert_eq!(past(), None);
}

/// One account, two Machines, each with a scope of its own.
#[test]
fn another_place_shares_the_holds_limits_and_numbers_of_its_account() {
    let mut host = policy();
    let mut far = place();
    far.machine = "far".into();
    host.places.insert(far.clone());
    host.limits.sessions_at_once = 1;
    let world = World::with(host);
    let service = &world.accounts;
    assert!(service.share("two", "none").is_err());
    service.share("two", ACCOUNT).unwrap();
    assert!(matches!(
        service.share("two", ACCOUNT),
        Err(Failed::AlreadyOpen)
    ));
    let sign_in = Login {
        machine: "far".into(),
        generation: 9,
    };
    service.logged_in("two", sign_in).unwrap();
    service.admission("two", Some(true)).unwrap();
    assert!(service.state(ACCOUNT).unwrap().logins["far"].usable);

    let mut there = start("s-far", 9);
    there.place = far;
    there.login = 9;
    drop(service.admit("two", &there).unwrap());
    service.hold("two", "stop").unwrap();
    assert_eq!(service.state(ACCOUNT).unwrap().holds.len(), 1);
    assert!(matches!(
        service
            .admit(ACCOUNT, &start("s-near", 10))
            .unwrap_err()
            .why,
        Reason::Held { .. }
    ));
    service.close().unwrap();
    assert!(service.state("two").unwrap().closed);
}
