//! Ways around the authority that a review found, each closed.
#![allow(clippy::disallowed_methods)]
mod common;
use std::collections::BTreeSet;
use std::pin::pin;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use account_authority::{
    Answer, Authority, By, CarriedSession, Extra, Failed, Item, Kind, Lift, Limits, Login, Owner,
    Place, Points, Policy, Reason, Report, Reported, Sent, Signal, SignalRule, Stage, State, Step,
};
use common::*;

fn pending(future: std::pin::Pin<&mut impl Future>) {
    assert!(future.poll(&mut context()).is_pending());
}

fn whole(world: &World, attempt: &account_authority::Attempt) {
    assert_eq!(world.send(attempt), Ok(Sent::Written));
    world.tell(attempt, Reported::Began);
    world.tell(attempt, Reported::Ended);
}

fn limits(sessions_at_once: u32) -> Extra {
    let limits = Limits {
        sessions_at_once,
        ..policy().limits
    };
    Extra {
        limits: Some(limits),
        ..Extra::default()
    }
}

#[test]
fn an_earlier_authority_writes_nothing_after_another_one_opened() {
    let mut world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    let first = Arc::clone(&world.accounts);
    world.reopen(false);
    world.accounts.hold(ACCOUNT, "stop").unwrap();
    let mut wire = Wire::default();
    let sent = finish(lease.send(&mut wire, b"frame", || Some(())));
    assert!(matches!(sent, Sent::NotWritten(_)), "{sent:?}");
    assert_eq!(wire.polls, 0);
    drop(first);
}

#[test]
fn an_earlier_authority_stops_in_the_middle_of_a_frame() {
    let mut world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    {
        let mut sending = pin!(lease.send(&mut wire, b"frame", || Some(())));
        pending(sending.as_mut());
        world.reopen(false);
        assert!(matches!(finish(sending), Sent::Unknown(_)));
    }
    assert_eq!(wire.bytes, b"fr");
}

#[test]
fn an_earlier_authority_never_replaces_what_the_later_one_stored() {
    let world = World::new();
    let later = Authority::new(world.kept.clone(), world.time.clone());
    later.open(ACCOUNT, policy(), &[], None).unwrap();
    let stored = world.kept.text();
    for number in 1..4 {
        assert!(world.ask(&start("s", number)).is_err());
        assert!(world.accounts.recover(ACCOUNT).is_err());
    }
    assert_eq!(world.kept.text(), stored);
}

#[test]
fn a_handover_that_is_over_cannot_be_told_again() {
    let world = World::new();
    world.hand(1, Step::GivenBack).unwrap();
    for step in steps(carried()) {
        let _ = world.hand(1, step);
    }
    assert_eq!(world.state().owner, Owner::Old);
    // A new one has a higher number.
    for step in steps(carried()) {
        world.hand(2, step).unwrap();
    }
    assert_eq!(world.state().owner, Owner::New);
}

#[test]
fn an_account_that_had_another_owner_needs_a_handover_for_good() {
    let mut own = policy();
    own.own_login_allowed = true;
    let world = World::with(own);
    world.hand(1, Step::GivenBack).unwrap();
    for number in 1..4 {
        let approval = "written down".into();
        assert!(world.hand(number, Step::OwnLogin { approval }).is_err());
    }
    assert_eq!(world.state().owner, Owner::Old);
}

#[test]
fn a_tighter_limit_stops_an_admitted_start() {
    let world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    world.accounts.configure(ACCOUNT, &[limits(0)]).unwrap();
    let mut wire = Wire::default();
    let sent = finish(lease.send(&mut wire, b"frame", || Some(())));
    assert!(matches!(sent, Sent::NotWritten(_)), "{sent:?}");
}

#[test]
fn a_worker_that_ended_stops_an_admitted_turn() {
    let world = World::new();
    world.worker("s", 1);
    world.time.pass(2 * MINUTE);
    let lease = world.accounts.admit(ACCOUNT, &turn("s", 2, 1)).unwrap();
    world.tell(&start("s", 1), Reported::Ended);
    let mut wire = Wire::default();
    let sent = finish(lease.send(&mut wire, b"frame", || Some(())));
    assert!(matches!(sent, Sent::NotWritten(_)), "{sent:?}");
}

#[test]
fn a_recovery_paces_an_admitted_turn() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    world.accounts.recover(ACCOUNT).unwrap();
    whole(&world, &turn("a", 3, 1));
    // This one had its turn before the next recovery begins.
    let lease = world.accounts.admit(ACCOUNT, &turn("a", 4, 1)).unwrap();
    world.accounts.recover(ACCOUNT).unwrap();
    let mut wire = Wire::default();
    let sent = finish(lease.send(&mut wire, b"frame", || Some(())));
    assert!(matches!(sent, Sent::NotWritten(_)), "{sent:?}");
}

/// Nothing leaves for an account whose last writer has to ask, as long as
/// nobody can be asked.
#[test]
fn an_account_that_needs_a_confirmation_stays_closed() {
    let mut confirmed = policy();
    confirmed.confirm_needed = true;
    let world = World::with(confirmed);
    let refusal = world.ask(&start("s", 1)).unwrap_err();
    assert_eq!(refusal.why, Reason::ConfirmNeeded);
}

#[test]
fn a_report_about_a_send_that_goes_on_frees_nothing() {
    let world = World::new();
    let first = start("s", 1);
    let lease = world.accounts.admit(ACCOUNT, &first).unwrap();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    let mut sending = pin!(lease.send(&mut wire, b"frame", || Some(())));
    pending(sending.as_mut());
    for what in [Reported::Began, Reported::Ended] {
        // Not lost: whoever told it hears that it has to be told again.
        let told = world.accounts.report(ACCOUNT, of(&first, what));
        assert!(matches!(told, Err(Failed::Refused(it)) if it.why == Reason::Leaving));
    }
    world.time.pass(4 * SECOND);
    assert!(world.ask(&start("s", 2)).is_err());
    assert_eq!(finish(sending), Sent::Written);
    // The same report counts now.
    assert_eq!(world.tell(&first, Reported::Began), Answer::Done);
}

#[test]
fn looking_at_the_state_loses_no_outcome() {
    let world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    let mut sending = pin!(lease.send(&mut wire, b"frame", || Some(())));
    pending(sending.as_mut());
    let (at, reached) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    *world.kept.during.lock().unwrap() = Some(Box::new(move || {
        at.send(()).unwrap();
        wait.lock().unwrap().recv().unwrap();
    }));
    let accounts = Arc::clone(&world.accounts);
    let change = thread::spawn(move || accounts.aside_seen(ACCOUNT, By::Person));
    reached.recv().unwrap();
    assert_eq!(finish(sending), Sent::Written);
    let stage = |state: &State| state.sessions["s"].start.as_ref().map(|it| it.stage);
    assert_eq!(stage(&world.state()), Some(Stage::Sent));
    go.send(()).unwrap();
    change.join().unwrap().unwrap();
    assert_eq!(stage(&world.state()), Some(Stage::Sent));
}

#[test]
fn a_send_that_never_begins_ends_with_its_lease() {
    let world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    let mut wire = Wire::plan([Take::Pending]);
    let mut sending = Box::pin(lease.send(&mut wire, b"frame", || Some(())));
    pending(sending.as_mut());
    world.time.pass(10 * SECOND);
    // Nobody polls the first one any more.
    world.ask(&start("t", 2)).unwrap();
    assert!(matches!(finish(sending), Sent::NotWritten(_)));
    assert!(wire.bytes.is_empty());
}

#[test]
fn a_send_that_stops_in_the_middle_ends_with_its_time() {
    let world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    let mut wire = Wire::plan([Take::Bytes(1), Take::Pending]);
    let mut sending = Box::pin(lease.send(&mut wire, b"frame", || Some(())));
    pending(sending.as_mut());
    world.time.pass(15 * SECOND);
    world.ask(&start("t", 2)).unwrap();
    let state = world.state();
    let entry = state.sessions["s"].start.as_ref().unwrap();
    assert_eq!(entry.stage, Stage::Unknown);
    assert!(matches!(finish(sending), Sent::Unknown(_)));
    assert_eq!(wire.bytes, b"f");
}

#[test]
fn a_recovery_that_cannot_be_stored_begins_all_the_same() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    whole(&world, &turn("a", 3, 1));
    world.kept.fault(Fault::Before);
    assert!(world.accounts.recover(ACCOUNT).is_err());
    world.kept.fault(Fault::None);
    whole(&world, &turn("a", 4, 1));
    let refusal = world.ask(&turn("b", 5, 2)).unwrap_err();
    assert_eq!(refusal.why, Reason::Pace);
}

/// Every field of a stored state has to be there.
#[test]
fn a_stored_state_without_a_field_is_refused() {
    fn without(value: &serde_json::Value, found: &mut Vec<serde_json::Value>) {
        match value {
            serde_json::Value::Object(fields) => {
                for name in fields.keys() {
                    let mut less = fields.clone();
                    less.remove(name);
                    found.push(less.into());
                    let mut inner = Vec::new();
                    without(&fields[name], &mut inner);
                    for part in inner {
                        let mut other = fields.clone();
                        other.insert(name.clone(), part);
                        found.push(other.into());
                    }
                }
            }
            serde_json::Value::Array(items) => {
                for (at, item) in items.iter().enumerate() {
                    let mut inner = Vec::new();
                    without(item, &mut inner);
                    for part in inner {
                        let mut other = items.clone();
                        other[at] = part;
                        found.push(other.into());
                    }
                }
            }
            _ => {}
        }
    }
    let world = World::new();
    world.worker("s", 1);
    world.accounts.signal(ACCOUNT, signal("limit")).unwrap();
    let text = world.kept.text();
    assert!(State::read(&text).is_ok());
    let mut less = Vec::new();
    without(&serde_json::from_slice(&text).unwrap(), &mut less);
    assert!(less.len() > 50);
    // What it was handed over with may leave things out; the rest may not.
    let accepted: Vec<_> = less
        .iter()
        .filter(|it| State::read(it.to_string().as_bytes()).is_ok())
        .collect();
    assert!(accepted.is_empty(), "{} accepted", accepted.len());
}

#[test]
fn an_older_copy_owns_nothing_and_knows_no_number() {
    let mut world = World::new();
    world.worker("s", 1);
    let older = world.kept.text();
    world.tell(&start("s", 1), Reported::Ended);
    world.time.pass(MINUTE);
    whole_start(&world, 7);
    world.hand(1, Step::GivenBack).unwrap();
    world.kept.put(older);
    world.reopen(true);
    world.time.pass(11 * MINUTE);
    let state = world.state();
    assert_eq!(state.owner, Owner::Unknown);
    assert!(state.logins.values().all(|it| !it.usable));
    let entry = state.sessions["s"].start.as_ref().unwrap();
    assert_eq!(entry.stage, Stage::Unknown);
    // Neither the lost handover nor a lost number comes again.
    for step in steps(carried()) {
        assert!(world.hand(2, step).is_err());
    }
    for step in steps(carried()) {
        world.hand(LOST + 1, step).unwrap();
    }
    let new = LOST + 1;
    world.accounts.logged_in(ACCOUNT, login(new)).unwrap();
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    for hold in world.state().holds {
        world
            .accounts
            .release(ACCOUNT, hold.id, By::Person)
            .unwrap();
    }
    world.time.pass(MINUTE);
    let mut again = start("t", 7);
    again.login = new;
    assert_eq!(world.ask(&again).unwrap_err().why, Reason::Repeated);
    again.number = LOST + 1;
    world.ask(&again).unwrap();
}

fn whole_start(world: &World, number: u64) {
    let start = start("t", number);
    world.send(&start).unwrap();
    world.tell(&start, Reported::Began);
    world.tell(&start, Reported::Ended);
}

#[test]
fn a_plugin_that_names_another_end_takes_no_hold_away() {
    let rule = SignalRule {
        reason: "again".into(),
        lift: Lift::Login,
        least_ms: 0,
        untold_ms: 0,
        by_group: false,
    };
    let world = World::new();
    let extra = extra_signal("limit", rule);
    world.accounts.configure(ACCOUNT, &[extra]).unwrap();
    let limit = Signal {
        login: Some(login(1)),
        for_ms: Some(HOUR),
        ..signal("limit")
    };
    world.accounts.signal(ACCOUNT, limit.clone()).unwrap();
    world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
    let reasons = |world: &World| -> BTreeSet<String> {
        let holds = world.state().holds;
        holds.into_iter().map(|it| it.reason).collect()
    };
    assert!(reasons(&world).contains("usage_limit"));
    // A late one still counts for the host's own rule.
    world.time.pass(2 * HOUR);
    assert!(world.ask(&start("s", 1)).is_err());
    world.accounts.signal(ACCOUNT, limit).unwrap();
    assert!(reasons(&world).contains("usage_limit"));
}

#[test]
fn a_hold_whose_time_is_over_is_not_shown_before_anybody_asks() {
    let world = World::new();
    let limit = Signal {
        for_ms: Some(HOUR),
        ..signal("limit")
    };
    world.accounts.signal(ACCOUNT, limit).unwrap();
    let held = || {
        let holds = world.accounts.state(ACCOUNT).unwrap().holds;
        holds.iter().any(|it| it.reason == "usage_limit")
    };
    assert!(held());
    world.time.pass(HOUR / 2);
    assert!(held());
    world.time.pass(2 * HOUR);
    assert!(!held());
    world.ask(&start("s", 1)).unwrap();
}

#[test]
fn a_person_starts_a_session_once_in_a_loop_however_many_are_kept() {
    let mut few = policy();
    few.limits.sessions_kept = 1;
    let mut world = World::with(few);
    world.crash();
    world.crash();
    assert!(world.state().looping);
    for (session, number) in [("a", 1), ("b", 2), ("a", 3)] {
        world.time.pass(MINUTE);
        let start = start(session, number);
        if number == 1 {
            world.send(&start).unwrap();
            world.tell(&start, Reported::Began);
            world.tell(&start, Reported::Ended);
        } else if world.send(&start).is_ok() {
            assert_ne!(session, "a", "it started twice");
            world.tell(&start, Reported::Began);
            world.tell(&start, Reported::Ended);
        }
    }
}

#[test]
fn a_person_who_sends_nothing_changes_nothing() {
    // Leave room for three program starts beyond the five reserved for people.
    // Only the two failures should prevent the last start.
    let mut limits = policy();
    limits.limits.starts_per_hour = 8;
    let world = World::with(limits);
    for number in 1..=2 {
        let start = by(By::Program, start("s", number));
        world.send(&start).unwrap();
        world.tell(&start, Reported::Failed);
        world.time.pass(MINUTE);
    }
    world.ask(&start("s", 3)).unwrap();
    world.time.pass(MINUTE);
    let program = by(By::Program, start("s", 4));
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::PersonNeeded);
}

#[test]
fn what_nobody_asked_for_is_apart_from_first_byte_to_first_byte() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    let first = by(By::Unasked, turn("a", 3, 1));
    let lease = world.accounts.admit(ACCOUNT, &first).unwrap();
    world.time.pass(9 * SECOND);
    let mut wire = Wire::default();
    finish(lease.send(&mut wire, b"frame", || Some(())));
    world.time.pass(6 * SECOND);
    let second = by(By::Unasked, turn("b", 4, 2));
    assert_eq!(world.ask(&second).unwrap_err().why, Reason::Pace);
}

#[test]
fn a_crash_after_a_late_first_byte_keeps_the_gap() {
    let mut quick = policy();
    quick.first_start_ms = SECOND;
    let mut world = World::with(quick);
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    world.time.pass(9 * SECOND);
    let mut wire = Wire::default();
    finish(lease.send(&mut wire, b"frame", || Some(())));
    world.crash();
    world.time.pass(7 * SECOND);
    let refusal = world.ask(&start("t", 2)).unwrap_err();
    assert_eq!(refusal.why, Reason::Pace);
}

#[test]
fn a_tighter_brake_counts_the_crashes_that_were() {
    let mut world = World::new();
    world.crash();
    world.time.pass(MINUTE);
    let program = by(By::Program, start("s", 1));
    let extra = Extra {
        brake_crashes: Some(1),
        ..Extra::default()
    };
    world.accounts.configure(ACCOUNT, &[extra]).unwrap();
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
}

#[test]
fn a_renewed_hold_keeps_its_end_by_the_time_of_day() {
    let mut world = World::new();
    let limit = |for_ms| Signal {
        for_ms: Some(for_ms),
        ..signal("limit")
    };
    world.accounts.signal(ACCOUNT, limit(HOUR)).unwrap();
    world.time.set(|now| now.day_ms -= 2 * HOUR);
    world.accounts.signal(ACCOUNT, limit(MINUTE)).unwrap();
    world.time.set(|now| {
        now.boot = Some("boot-2".into());
        now.up_ms = SECOND;
        now.day_ms += 2 * HOUR;
    });
    world.accounts.close().unwrap();
    world.crash();
    world.time.pass(30 * MINUTE);
    let refusal = world.ask(&start("s", 1)).unwrap_err();
    let hold = "usage_limit".into();
    assert_eq!(refusal.why, Reason::Held { hold });
}

#[test]
fn too_many_holds_give_no_sign_in_back() {
    let world = World::new();
    for number in 0..255 {
        world.accounts.hold(ACCOUNT, &format!("{number}")).unwrap();
    }
    let rejected = Signal {
        login: Some(login(1)),
        ..signal("sign_in")
    };
    world.accounts.signal(ACCOUNT, rejected).unwrap();
    for number in 255..260 {
        world.accounts.hold(ACCOUNT, &format!("{number}")).unwrap();
    }
    for hold in world.state().holds {
        let _ = world.accounts.release(ACCOUNT, hold.id, By::Person);
    }
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    world.time.pass(MINUTE);
    assert!(world.ask(&start("s", 1)).is_err());
    assert!(world.state().holds.len() <= 257);
}

#[test]
fn a_rejected_sign_in_beyond_the_most_holds_needs_a_new_one() {
    let world = World::new();
    for number in 0..256 {
        world.accounts.hold(ACCOUNT, &format!("{number}")).unwrap();
    }
    let rejected = Signal {
        login: Some(login(1)),
        ..signal("sign_in")
    };
    world.accounts.signal(ACCOUNT, rejected).unwrap();
    for hold in world.state().holds {
        let _ = world.accounts.release(ACCOUNT, hold.id, By::Person);
    }
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    world.time.pass(MINUTE);
    assert_eq!(world.ask(&start("s", 1)).unwrap_err().why, Reason::Login);
}

/// Everything that a lease was given for is asked again, so a second one is
/// never needed at the same time.
#[test]
fn one_attempt_of_an_account_leaves_at_a_time() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    let lease = world.accounts.admit(ACCOUNT, &turn("a", 3, 1)).unwrap();
    assert!(world.ask(&turn("b", 4, 2)).is_err());
    drop(lease);
    world.ask(&turn("b", 4, 2)).unwrap();
}

#[test]
fn a_policy_names_every_point() {
    let mut none = policy();
    none.alone.account = Points {
        full: 0,
        back_ms: MINUTE,
    };
    let world = World::with(Policy { ..none });
    world.worker("s", 1);
    world.time.pass(2 * MINUTE);
    let program = by(By::Program, to(Kind::Turn, "s", 2, 1));
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::Spent);
}

#[test]
fn a_turn_that_began_to_leave_before_a_recovery_is_none_of_its_round() {
    let world = World::new();
    for (name, number) in [("a", 1), ("b", 2)] {
        begun(&world, name, number);
    }
    world.time.pass(11 * MINUTE);
    let turn_a = turn("a", 3, 1);
    let lease = world.accounts.admit(ACCOUNT, &turn_a).unwrap();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending, Take::Bytes(3)]);
    let mut sending = Box::pin(lease.send(&mut wire, b"frame", || Some(())));
    pending(sending.as_mut());
    world.accounts.recover(ACCOUNT).unwrap();
    assert_eq!(finish(sending), Sent::Written);
    world.tell(&turn_a, Reported::Began);
    world.tell(&turn_a, Reported::Ended);
    world.time.pass(30 * SECOND);
    whole(&world, &turn("b", 4, 2));
    // The session takes its turn like all others.
    assert_eq!(world.ask(&turn("a", 5, 1)).unwrap_err().why, Reason::Pace);
}

fn begun(world: &World, name: &str, number: u64) {
    world.time.pass(MINUTE);
    let start = start(name, number);
    assert_eq!(world.send(&start), Ok(Sent::Written));
    world.tell(&start, Reported::Began);
}

/// All that has to be told again after an older copy, but for one sign-in.
fn takes_over_again(world: &World, items: Vec<Item>, sessions: &[&str]) {
    let mut carried = carried();
    let told = CarriedSession {
        points_used: Some(0),
        unasked: Some(0),
        failed: Some(0),
    };
    let told = sessions.iter().map(|id| ((*id).into(), told.clone()));
    carried.sessions = Some(told.collect());
    let mut all = steps(carried);
    all[2] = Step::Uncertain { items };
    for step in all {
        world.hand(LOST + 1, step).unwrap();
    }
}

fn a_person_looks(world: &World) {
    for hold in world.state().holds {
        let _ = world.accounts.release(ACCOUNT, hold.id, By::Person);
    }
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    world.time.pass(MINUTE);
}

#[test]
fn no_session_that_comes_back_forgets_what_an_older_copy_lost() {
    let mut world = World::new();
    world.reopen(true);
    let item = Item {
        session: "s".into(),
        id: "x".into(),
    };
    takes_over_again(&world, vec![item], &["t"]);
    let ended = Report {
        session: "s".into(),
        id: "x".into(),
        number: 0,
        what: Reported::Ended,
    };
    let settled = world.accounts.report(ACCOUNT, ended).unwrap();
    assert_eq!(settled, Answer::Done);
    let new = LOST + 1;
    world.accounts.logged_in(ACCOUNT, login(new)).unwrap();
    a_person_looks(&world);
    for session in ["s", "t", "u"] {
        let mut lost = start(session, 7);
        lost.login = new;
        assert_eq!(world.ask(&lost).unwrap_err().why, Reason::Repeated);
        lost.number = LOST + 1;
        world.ask(&lost).unwrap();
    }
}

#[test]
fn a_sign_in_that_an_older_copy_lost_never_counts() {
    let mut world = World::new();
    world.reopen(true);
    takes_over_again(&world, Vec::new(), &[]);
    let late = world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
    assert_eq!(late, Answer::Late);
    a_person_looks(&world);
    let mut lost = start("s", LOST + 1);
    lost.login = 2;
    assert_eq!(world.ask(&lost).unwrap_err().why, Reason::Login);
}

#[test]
fn a_send_whose_time_ends_during_a_save_is_settled_after_it() {
    let world = World::new();
    let first = start("s", 1);
    let lease = world.accounts.admit(ACCOUNT, &first).unwrap();
    let mut wire = Wire::plan([Take::Bytes(2), Take::Pending]);
    let mut sending = pin!(lease.send(&mut wire, b"frame", || Some(())));
    pending(sending.as_mut());
    let (at, reached) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    *world.kept.during.lock().unwrap() = Some(Box::new(move || {
        at.send(()).unwrap();
        wait.lock().unwrap().recv().unwrap();
    }));
    let accounts = Arc::clone(&world.accounts);
    let change = thread::spawn(move || accounts.aside_seen(ACCOUNT, By::Person));
    reached.recv().unwrap();
    world.time.pass(6 * SECOND);
    assert!(matches!(finish(sending), Sent::Unknown(_)));
    go.send(()).unwrap();
    change.join().unwrap().unwrap();
    *world.kept.during.lock().unwrap() = None;
    let entry = world.state().sessions["s"].start.clone().unwrap();
    assert_eq!(entry.stage, Stage::Unknown);
    assert_eq!(world.tell(&first, Reported::Ended), Answer::Done);
    world.time.pass(MINUTE);
    world.ask(&start("s", 2)).unwrap();
}

#[test]
fn after_too_many_holds_every_machine_signs_in_anew() {
    let mut two = policy();
    let other = Place {
        machine: "other".into(),
        ..place()
    };
    two.places.insert(other.clone());
    let world = World::with(two);
    for number in 0..256 {
        world.accounts.hold(ACCOUNT, &format!("{number}")).unwrap();
    }
    let rejected = Signal {
        login: Some(login(1)),
        ..signal("sign_in")
    };
    world.accounts.signal(ACCOUNT, rejected).unwrap();
    let there = Login {
        machine: "other".into(),
        generation: 1,
    };
    world.accounts.logged_in(ACCOUNT, there).unwrap();
    a_person_looks(&world);
    let mut start = start("s", 1);
    start.place = other;
    assert_eq!(world.ask(&start).unwrap_err().why, Reason::Login);
    world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    world.ask(&start).unwrap();
}

#[test]
fn a_question_beside_a_turn_is_not_the_turn_of_its_session() {
    let world = World::new();
    world.worker("a", 1);
    world.time.pass(2 * MINUTE);
    world.accounts.recover(ACCOUNT).unwrap();
    whole(&world, &to(Kind::Aside, "a", 2, 1));
    world.worker("b", 3);
    assert_eq!(world.ask(&turn("a", 4, 1)).unwrap_err().why, Reason::Pace);
}

/// The second of two points is used one second before the first is back.
fn both_points_used() -> World {
    let mut few = policy();
    few.alone.session.full = 2;
    let world = World::with(few);
    world.worker("s", 1);
    world.time.pass(2 * MINUTE);
    let program = |number| by(By::Program, turn("s", number, 1));
    whole(&world, &program(2));
    world.time.pass(5 * MINUTE - SECOND);
    assert_eq!(world.send(&program(3)), Ok(Sent::Written));
    world
}

#[test]
fn a_late_report_gives_no_point_back() {
    let world = both_points_used();
    world.time.pass(6 * MINUTE);
    let third = by(By::Program, turn("s", 3, 1));
    world.tell(&third, Reported::Began);
    world.tell(&third, Reported::Ended);
    let next = by(By::Program, turn("s", 4, 1));
    assert_eq!(world.ask(&next).unwrap_err().why, Reason::Spent);
}

#[test]
fn a_crash_gives_no_point_back() {
    let mut world = both_points_used();
    world.time.pass(6 * MINUTE);
    world.crash();
    assert!(world.state().sessions["s"].used.spent);
}

fn longer_window() -> Extra {
    Extra {
        brake_window_ms: Some(HOUR),
        ..Extra::default()
    }
}

#[test]
fn a_loop_that_ended_does_not_begin_again_with_a_longer_window() {
    let mut few = policy();
    few.limits.sessions_kept = 1;
    let mut world = World::with(few);
    world.crash();
    world.crash();
    for (session, number) in [("a", 1), ("b", 2)] {
        world.time.pass(11 * MINUTE);
        let start = start(session, number);
        world.send(&start).unwrap();
        world.tell(&start, Reported::Began);
        world.tell(&start, Reported::Ended);
    }
    world
        .accounts
        .configure(ACCOUNT, &[longer_window()])
        .unwrap();
    world.accounts.aside_seen(ACCOUNT, By::Person).unwrap();
    assert!(!world.state().looping);
    let program = by(By::Program, start("c", 3));
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
}

#[test]
fn a_longer_window_waits_for_a_person_whatever_was_forgotten() {
    let mut world = World::new();
    world.crash();
    world.time.pass(11 * MINUTE);
    world.accounts.aside_seen(ACCOUNT, By::Person).unwrap();
    world.crash();
    world.time.pass(MINUTE);
    let program = by(By::Program, start("s", 1));
    world.ask(&program).unwrap();
    world
        .accounts
        .configure(ACCOUNT, &[longer_window()])
        .unwrap();
    let program = by(By::Program, start("s", 2));
    let refusal = world.ask(&program).unwrap_err();
    assert_eq!((refusal.why, refusal.again_ms), (Reason::CrashLoop, None));
    // Another process sees the same, and so does a person's start.
    world.accounts.close().unwrap();
    world.crash();
    world.time.pass(MINUTE);
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
    world.accounts.configure(ACCOUNT, &[]).unwrap();
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
    world.ask(&start("s", 2)).unwrap();
    assert!(world.accounts.brake_seen(ACCOUNT, By::Program).is_err());
    world.accounts.brake_seen(ACCOUNT, By::Person).unwrap();
    world.ask(&by(By::Program, start("s", 3))).unwrap();
}

#[test]
fn an_opening_with_a_tighter_brake_waits_for_a_person() {
    let mut world = World::new();
    world.accounts.close().unwrap();
    world.policy.brake_crashes = 1;
    world.crash();
    world.time.pass(MINUTE);
    let program = by(By::Program, start("s", 1));
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
}

/// A program uses both points of session "s" within a second, and the process
/// ends before the second one is settled. "t" has a worker as well.
fn reboots_with_a_point_open(boots: [Option<&str>; 3]) -> World {
    let boot = |world: &World, at: usize, up_ms: u64| {
        let boot = boots[at].map(String::from);
        world.time.set(|now| (now.boot, now.up_ms) = (boot, up_ms));
    };
    let mut few = policy();
    few.alone.session.full = 2;
    let mut world = World::with(few);
    boot(&world, 0, HOUR);
    world.accounts.close().unwrap();
    world.crash();
    world.accounts.brake_seen(ACCOUNT, By::Person).unwrap();
    world.time.pass(MINUTE);
    world.worker("s", 1);
    world.worker("t", 2);
    world.time.pass(2 * MINUTE);
    whole(&world, &by(By::Program, turn("s", 3, 1)));
    world.accounts.close().unwrap();
    boot(&world, 1, 10 * HOUR);
    world.crash();
    world.accounts.brake_seen(ACCOUNT, By::Person).unwrap();
    world.time.pass(MINUTE);
    let second = by(By::Program, turn("s", 4, 1));
    assert_eq!(world.send(&second), Ok(Sent::Written));
    boot(&world, 2, 10 * SECOND);
    world.crash();
    world.time.pass(MINUTE);
    world
}

#[test]
fn a_reboot_gives_no_point_back() {
    for boots in [[Some("1"), Some("2"), Some("3")], [None; 3]] {
        let world = reboots_with_a_point_open(boots);
        assert!(world.state().sessions["s"].used.spent, "{boots:?}");
    }
}

#[test]
fn without_the_name_of_the_boot_a_person_has_to_look_first() {
    let world = reboots_with_a_point_open([Some("1"), Some("1"), None]);
    let program_turn = by(By::Program, turn("t", 5, 2));
    let program_start = by(By::Program, start("u", 5));
    for program in [&program_turn, &program_start] {
        assert_eq!(world.ask(program).unwrap_err().why, Reason::CrashLoop);
    }
    world.ask(&turn("t", 5, 2)).unwrap();
    world.accounts.brake_seen(ACCOUNT, By::Person).unwrap();
    world.ask(&by(By::Program, turn("t", 6, 2))).unwrap();
}

#[test]
fn a_tighter_brake_is_stored_before_it_is_confirmed() {
    let mut world = World::new();
    world
        .accounts
        .configure(ACCOUNT, &[longer_window()])
        .unwrap();
    // Neither the old policy nor a new process forgets it.
    world.accounts.configure(ACCOUNT, &[]).unwrap();
    let program = by(By::Program, start("s", 1));
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
    world.crash();
    world.time.pass(MINUTE);
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
}

#[test]
fn a_tighter_brake_that_cannot_be_stored_closes_the_account() {
    let world = World::new();
    let lease = world.accounts.admit(ACCOUNT, &start("s", 1)).unwrap();
    world.kept.disk.lock().unwrap().fault = Fault::Before;
    let told = world.accounts.configure(ACCOUNT, &[longer_window()]);
    assert!(matches!(told, Err(Failed::NotStored(_))), "{told:?}");
    let mut wire = Wire::default();
    let sent = finish(lease.send(&mut wire, b"frame", || Some(())));
    assert!(matches!(sent, Sent::NotWritten(_)), "{sent:?}");
    assert_eq!(
        world.ask(&start("s", 2)).unwrap_err().why,
        Reason::NotStored
    );
    world.kept.disk.lock().unwrap().fault = Fault::default();
    let program = by(By::Program, start("s", 3));
    assert_eq!(world.ask(&program).unwrap_err().why, Reason::CrashLoop);
    world.ask(&start("s", 3)).unwrap();
}

#[test]
fn a_looser_policy_gives_no_point_back_that_was_used_before() {
    let world = World::new();
    world.worker("s", 1);
    world.time.pass(2 * MINUTE);
    let mut alone = policy().alone;
    alone.session.full = 1;
    let extra = Extra {
        alone: Some(alone),
        ..Extra::default()
    };
    world.accounts.configure(ACCOUNT, &[extra]).unwrap();
    let last = by(By::Program, turn("s", 2, 1));
    assert_eq!(world.send(&last), Ok(Sent::Written));
    world.accounts.configure(ACCOUNT, &[]).unwrap();
    world.tell(&last, Reported::Began);
    world.tell(&last, Reported::Ended);
    let next = by(By::Program, turn("s", 3, 1));
    assert_eq!(world.ask(&next).unwrap_err().why, Reason::Spent);
}

#[test]
fn points_are_given_back_when_nothing_is_leaving() {
    let world = World::new();
    world.worker("s", 1);
    world.time.pass(2 * MINUTE);
    let program = by(By::Program, turn("s", 2, 1));
    let lease = world.accounts.admit(ACCOUNT, &program).unwrap();
    let refill = || world.accounts.refill(ACCOUNT, Some("s"), By::Person);
    let told = refill();
    assert!(matches!(told, Err(Failed::Refused(it)) if it.why == Reason::Leaving));
    drop(lease);
    assert_eq!(refill(), Ok(Answer::Done));
}
