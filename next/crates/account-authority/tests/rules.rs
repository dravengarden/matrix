//! What an account allows, one ability after the other.
mod common;
use std::collections::{BTreeMap, BTreeSet};

use account_authority::{
    Alone, Answer, Aside, Attempt, Authority, By, Carried, CarriedHold, CarriedSession, Clock,
    Extra, Failed, Item, Kind, Lift, Limits, Op, Owner, Place, Points, Policy, Reason, Report,
    Reported, Sent, Signal, SignalRule, Stage, Step, apply,
};
use common::*;

fn why(world: &World, attempt: &Attempt) -> Reason {
    world.ask(attempt).unwrap_err().why
}

fn held(hold: &str) -> Reason {
    Reason::Held { hold: hold.into() }
}

fn in_groups(groups: &[&str], attempt: Attempt) -> Attempt {
    let groups = groups.iter().map(|it| (*it).to_owned()).collect();
    Attempt {
        groups: Some(groups),
        ..attempt
    }
}

/// Runs a turn to its end.
fn whole(world: &World, attempt: &Attempt) {
    assert_eq!(world.send(attempt), Ok(Sent::Written));
    world.tell(attempt, Reported::Began);
    world.tell(attempt, Reported::Ended);
}

/// Stops as planned and starts again.
fn restart(world: &mut World) {
    world.accounts.close().unwrap();
    world.crash();
}

#[test]
fn what_is_not_known_is_not_allowed() {
    let world = World::empty(policy());
    world.time.pass(HOUR);
    let owner = Owner::Unknown;
    assert_eq!(why(&world, &start("s", 1)), Reason::Owner { owner });

    let world = World::new();
    for (granted, known) in [(None, false), (Some(false), true)] {
        world.accounts.admission(ACCOUNT, granted).unwrap();
        assert_eq!(why(&world, &start("s", 1)), Reason::NotAdmitted { known });
    }
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();

    let elsewhere = Attempt {
        place: Place {
            exit: "another".into(),
            ..place()
        },
        ..start("s", 1)
    };
    assert_eq!(why(&world, &elsewhere), Reason::Place);
    let wrong = Attempt {
        login: 2,
        ..start("s", 1)
    };
    assert_eq!(why(&world, &wrong), Reason::Login);
    assert!(world.accounts.admit("unknown", &start("s", 1)).is_err());
}

#[test]
fn an_admission_has_to_be_told_again_after_a_restart() {
    let world = World::new();
    world.accounts.close().unwrap();
    let accounts = Authority::new(world.kept.clone(), world.time.clone());
    accounts.open(ACCOUNT, policy(), &[], None).unwrap();
    world.time.pass(11 * MINUTE);
    let refusal = accounts.admit(ACCOUNT, &start("s", 1)).unwrap_err();
    assert_eq!(refusal.why, Reason::NotAdmitted { known: false });
}

#[test]
fn a_rejected_sign_in_ends_only_with_a_newer_one() {
    let mut world = World::new();
    let rejected = Signal {
        login: Some(login(1)),
        ..signal("sign_in")
    };
    world.accounts.signal(ACCOUNT, rejected.clone()).unwrap();
    world.time.pass(1_000 * HOUR);
    world.crash();
    world.time.pass(11 * MINUTE);
    assert_eq!(why(&world, &start("s", 1)), held("sign_in_rejected"));
    let hold = world.state().holds[0].id;
    assert!(world.accounts.release(ACCOUNT, hold, By::Person).is_err());
    let same = world.accounts.logged_in(ACCOUNT, login(1));
    assert_eq!(same, Ok(Answer::Same));
    assert_eq!(why(&world, &start("s", 1)), held("sign_in_rejected"));
    world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
    assert!(world.state().holds.is_empty());
    // A late report about the old one changes nothing.
    assert_eq!(world.accounts.signal(ACCOUNT, rejected), Ok(Answer::Late));
    assert!(world.state().holds.is_empty());
}

#[test]
fn a_rejected_sign_in_that_nobody_can_name_waits_for_a_person() {
    for unknown in [None, Some(login(7))] {
        let world = World::new();
        let rejected = Signal {
            login: unknown,
            ..signal("sign_in")
        };
        world.accounts.signal(ACCOUNT, rejected).unwrap();
        world.accounts.logged_in(ACCOUNT, login(8)).unwrap();
        assert_eq!(world.state().holds[0].lift, Lift::Person);
    }
}

#[test]
fn a_verification_waits_for_the_person_who_has_seen_it() {
    let world = World::new();
    world.accounts.signal(ACCOUNT, signal("verify")).unwrap();
    let seen = world.state().holds[0].id;
    world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
    // It came again after the person looked.
    world.accounts.signal(ACCOUNT, signal("verify")).unwrap();
    let early = world.accounts.release(ACCOUNT, seen, By::Person);
    assert_eq!(early, Ok(Answer::NoMatch));
    let hold = world.state().holds[0].id;
    for by in [By::Program, By::Unasked] {
        assert!(world.accounts.release(ACCOUNT, hold, by).is_err());
    }
    assert_eq!(world.state().holds.len(), 1);
    world.accounts.release(ACCOUNT, hold, By::Person).unwrap();
    assert!(world.state().holds.is_empty());
}

#[test]
fn only_a_listed_signal_holds_unless_the_policy_says_so() {
    let world = World::new();
    let told = world.accounts.signal(ACCOUNT, signal("some error"));
    assert_eq!(told, Ok(Answer::Unlisted));
    world.ask(&start("s", 1)).unwrap();

    let mut strict = policy();
    strict.unlisted_signal_holds = true;
    let world = World::with(strict);
    let told = world.accounts.signal(ACCOUNT, signal("some error"));
    assert_eq!(told, Ok(Answer::Done));
    assert_eq!(why(&world, &start("s", 1)), held("unlisted_signal"));
}

#[test]
fn a_weaker_signal_replaces_no_stronger_hold() {
    let world = World::new();
    world.accounts.hold(ACCOUNT, "disabled").unwrap();
    let limit = Signal {
        for_ms: Some(MINUTE),
        ..signal("limit")
    };
    world.accounts.signal(ACCOUNT, limit).unwrap();
    world.time.pass(2 * HOUR);
    assert_eq!(why(&world, &start("s", 1)), held("disabled"));
}

#[test]
fn a_usage_limit_closes_its_group_until_its_end() {
    let limit = |for_ms| Signal {
        group: Some("large".into()),
        for_ms,
        ..signal("limit")
    };
    let large = in_groups(&["large", "all"], start("s", 1));
    let world = World::new();
    let told = limit(Some(30 * MINUTE));
    world.accounts.signal(ACCOUNT, told).unwrap();
    // A shorter one does not shorten it.
    world.accounts.signal(ACCOUNT, limit(Some(MINUTE))).unwrap();
    world.time.pass(29 * MINUTE);
    assert_eq!(why(&world, &large), held("usage_limit"));
    // What draws on unknown groups may draw on this one.
    assert_eq!(why(&world, &start("s", 1)), held("usage_limit"));
    world.ask(&in_groups(&["small"], start("t", 2))).unwrap();
    world.time.pass(MINUTE);
    world.ask(&large).unwrap();

    // Without an end, or with one that is not believed, it takes an hour.
    for told in [None, Some(9 * 24 * HOUR)] {
        let world = World::new();
        world.accounts.signal(ACCOUNT, limit(told)).unwrap();
        world.time.pass(HOUR - 1);
        assert_eq!(why(&world, &large), held("usage_limit"));
        world.time.pass(1);
        world.ask(&large).unwrap();
    }
}

#[test]
fn a_group_can_also_wait_for_a_person() {
    let mut policy = policy();
    let rules = policy.signals.get_mut("limit").unwrap();
    rules[0].lift = Lift::Person;
    let mut state = World::new().state();
    let now = World::new().time.now();
    let mut refuse = |group: Option<&str>| {
        let signal = Signal {
            group: group.map(Into::into),
            ..signal("limit")
        };
        apply(&mut state, &policy, &now, &Op::Signal { signal }).unwrap();
        state.clone()
    };
    let known = |name: &str| BTreeSet::from([name.to_owned()]);
    let held = refuse(Some("large"));
    assert!(held.hold_for(Some(&known("large"))).is_some());
    assert!(held.hold_for(None).is_some());
    assert!(held.hold_for(Some(&known("small"))).is_none());
    // A refusal that names no group closes them all.
    let held = refuse(None);
    assert!(held.hold_for(Some(&known("small"))).is_some());
}

#[test]
fn a_clock_that_is_set_ends_no_hold_and_gives_no_start() {
    let world = World::new();
    world.accounts.signal(ACCOUNT, signal("limit")).unwrap();
    // The time of day jumps ahead and back.
    world.time.set(|now| now.day_ms += 100 * HOUR);
    assert_eq!(why(&world, &start("s", 1)), held("usage_limit"));
    world.time.set(|now| now.day_ms -= 200 * HOUR);
    assert_eq!(why(&world, &start("s", 1)), held("usage_limit"));
    world.time.pass(HOUR);
    assert_eq!(world.send(&start("s", 1)), Ok(Sent::Written));
    // Even if the time since boot goes back.
    world.time.set(|now| now.up_ms -= 30 * MINUTE);
    assert_eq!(why(&world, &start("t", 2)), Reason::Pace);
}

#[test]
fn a_hold_survives_a_reboot_whose_clock_went_back() {
    let mut world = World::new();
    world.accounts.signal(ACCOUNT, signal("limit")).unwrap();
    world.time.set(|now| {
        now.boot = Some("boot-2".into());
        now.up_ms = 5 * SECOND;
        now.day_ms -= 24 * HOUR;
    });
    world.crash();
    world.time.pass(2 * HOUR);
    assert_eq!(why(&world, &start("s", 1)), held("usage_limit"));
    world.time.pass(24 * HOUR);
    world.ask(&start("s", 1)).unwrap();
}

#[test]
fn a_held_account_lets_a_running_turn_end_and_sends_nothing_more() {
    let world = World::new();
    world.worker("s", 1);
    let running = turn("s", 2, 1);
    world.send(&running).unwrap();
    world.tell(&running, Reported::Began);
    world.accounts.hold(ACCOUNT, "disabled").unwrap();
    for kind in [Kind::More, Kind::Aside, Kind::Turn] {
        assert_eq!(why(&world, &to(kind, "s", 3, 1)), held("disabled"));
    }
    assert_eq!(world.tell(&running, Reported::Ended), Answer::Done);
    assert_eq!(why(&world, &turn("s", 4, 1)), held("disabled"));
}

#[test]
fn after_a_release_the_sessions_take_turns() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    // An account that has recovered delays no turn.
    whole(&world, &turn("a", 3, 1));
    whole(&world, &turn("b", 4, 2));
    world.accounts.hold(ACCOUNT, "stop").unwrap();
    let hold = world.state().holds[0].id;
    world.time.pass(MINUTE);
    world.accounts.release(ACCOUNT, hold, By::Person).unwrap();
    whole(&world, &turn("a", 5, 1));
    assert_eq!(why(&world, &turn("b", 6, 2)), Reason::Pace);
    // Who had a turn is not delayed again.
    whole(&world, &turn("a", 7, 1));
    world.time.pass(15 * SECOND);
    whole(&world, &turn("b", 8, 2));
}

#[test]
fn what_no_person_sends_waits_longer_while_the_account_recovers() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.accounts.recover(ACCOUNT).unwrap();
    world.time.pass(15 * SECOND);
    let program = by(By::Program, turn("a", 3, 1));
    assert_eq!(why(&world, &program), Reason::Pace);
    whole(&world, &turn("b", 4, 2));
    world.time.pass(30 * SECOND);
    whole(&world, &program);
}

#[test]
fn a_sign_in_that_ended_stays_so_after_a_restart() {
    let mut world = World::new();
    world.accounts.logged_out(ACCOUNT, "machine").unwrap();
    restart(&mut world);
    world.time.pass(MINUTE);
    let late = world.accounts.logged_in(ACCOUNT, login(1));
    assert_eq!(late, Ok(Answer::Late));
    assert_eq!(why(&world, &start("s", 1)), Reason::Login);
}

#[test]
fn a_restart_and_a_connection_begin_the_turns_again() {
    let mut world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    restart(&mut world);
    // Nobody knows what the last process sent.
    let refusal = world.ask(&turn("a", 3, 1)).unwrap_err();
    assert_eq!(refusal.again_ms, Some(15 * SECOND));
    world.time.pass(15 * SECOND);
    whole(&world, &turn("a", 4, 1));
    assert_eq!(why(&world, &turn("b", 5, 2)), Reason::Pace);
    world.time.pass(15 * SECOND);
    whole(&world, &turn("b", 6, 2));

    world.accounts.recover(ACCOUNT).unwrap();
    assert_eq!(why(&world, &turn("a", 7, 1)), Reason::Pace);
}

#[test]
fn a_recovery_lasts_as_long_as_somebody_waits() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.accounts.recover(ACCOUNT).unwrap();
    for _ in 0..5 {
        world.time.pass(50 * SECOND);
        assert_eq!(why(&world, &start("a", 9)), Reason::Open);
    }
    world.time.pass(50 * SECOND);
    whole(&world, &turn("a", 10, 1));
    assert_eq!(why(&world, &turn("b", 11, 2)), Reason::Pace);
    world.time.pass(MINUTE);
    whole(&world, &turn("b", 12, 2));
    assert!(world.state().round.is_none());
}

#[test]
fn a_crash_loop_starts_nothing_but_what_a_person_does_once() {
    let mut world = roomy();
    world.worker("a", 1);
    world.crash();
    assert!(!world.state().looping);
    world.time.pass(MINUTE);
    world.crash();
    world.time.pass(MINUTE);
    for by_whom in [By::Program, By::Unasked] {
        let asked = by(by_whom, start("s", 2));
        assert_eq!(why(&world, &asked), Reason::CrashLoop);
    }
    // What nobody asked for does not go to a running worker either.
    let timer = by(By::Unasked, turn("a", 3, 1));
    assert_eq!(why(&world, &timer), Reason::CrashLoop);
    whole(&world, &by(By::Program, turn("a", 4, 1)));
    world.time.pass(MINUTE);
    let first = start("s", 5);
    world.send(&first).unwrap();
    world.tell(&first, Reported::Failed);
    world.time.pass(MINUTE);
    assert_eq!(why(&world, &start("s", 6)), Reason::CrashLoop);
    // Only one process that lasts ends it.
    let program = by(By::Program, start("t", 7));
    for _ in 0..3 {
        restart(&mut world);
        world.time.pass(9 * MINUTE);
    }
    assert_eq!(why(&world, &program), Reason::CrashLoop);
    world.time.pass(MINUTE);
    world.ask(&program).unwrap();
}

#[test]
fn planned_restarts_are_no_loop_and_a_reboot_hides_none() {
    let mut world = World::new();
    for _ in 0..5 {
        restart(&mut world);
    }
    assert!(!world.state().looping);
    world.crash();
    world.time.set(|now| {
        now.boot = Some("boot-2".into());
        now.up_ms = SECOND;
        now.day_ms = 1;
    });
    world.crash();
    assert!(world.state().looping);
}

#[test]
fn an_older_copy_waits_for_a_person() {
    let mut world = World::new();
    world.worker("a", 1);
    world.send(&turn("a", 2, 1)).unwrap();
    // This change stores that the turn was sent.
    world.accounts.recover(ACCOUNT).unwrap();
    world.reopen(true);
    world.time.pass(11 * MINUTE);
    let owner = Owner::Unknown;
    assert_eq!(why(&world, &start("s", LOST + 1)), Reason::Owner { owner });
    let state = world.state();
    let entry = state.sessions["a"].turn.as_ref().unwrap();
    assert_eq!(entry.stage, Stage::Unknown);
    assert_eq!(state.holds[0].reason, "older_copy");
    assert_eq!(state.holds[0].lift, Lift::Person);
}

#[test]
fn the_limits_count_what_is_open_and_what_started() {
    let world = World::new();
    for number in 1..=4 {
        world.worker(&format!("s{number}"), number);
    }
    world.time.pass(MINUTE);
    assert_eq!(why(&world, &start("t", 10)), Reason::SessionsAtOnce);
    for number in 1..=3 {
        let turn = turn(&format!("s{number}"), 10 + number, number);
        world.send(&turn).unwrap();
        world.tell(&turn, Reported::Began);
    }
    assert_eq!(why(&world, &turn("s4", 20, 4)), Reason::TurnsAtOnce);
    // A worker that ends makes room, but the starts of the hour stay.
    for (number, next) in [(1, 21), (2, 22)] {
        let session = format!("s{number}");
        world.tell(&start(&session, number), Reported::Ended);
        world.worker(&session, next);
        world.tell(&start(&session, next), Reported::Ended);
    }
    world.time.pass(MINUTE);
    let refusal = world.ask(&start("s1", 30)).unwrap_err();
    assert_eq!(refusal.why, Reason::StartsPerHour);
    world.time.pass(refusal.again_ms.unwrap());
    world.ask(&start("s1", 31)).unwrap();
}

#[test]
fn a_worker_gets_only_what_was_meant_for_it() {
    let world = World::new();
    world.worker("s", 1);
    assert_eq!(why(&world, &turn("s", 2, 9)), Reason::Worker);
    assert_eq!(why(&world, &to(Kind::More, "s", 2, 1)), Reason::Worker);
    // It keeps the sign-in it was started with.
    world.accounts.logged_in(ACCOUNT, login(2)).unwrap();
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    world.time.pass(2 * MINUTE);
    let newer = Attempt {
        login: 2,
        ..turn("s", 3, 1)
    };
    assert_eq!(why(&world, &newer), Reason::Worker);
    assert_eq!(why(&world, &turn("s", 3, 1)), Reason::Login);
}

#[test]
fn one_turn_at_a_time_and_more_only_for_one_that_runs() {
    let world = World::new();
    world.worker("s", 1);
    let first = turn("s", 2, 1);
    world.send(&first).unwrap();
    assert_eq!(why(&world, &to(Kind::More, "s", 3, 1)), Reason::Worker);
    world.tell(&first, Reported::Began);
    assert_eq!(why(&world, &turn("s", 3, 1)), Reason::Open);
    let more = to(Kind::More, "s", 4, 1);
    world.send(&more).unwrap();
    assert_eq!(why(&world, &to(Kind::More, "s", 5, 1)), Reason::Open);
    world.tell(&more, Reported::Began);
    world.ask(&to(Kind::More, "s", 6, 1)).unwrap();
}

#[test]
fn what_no_person_sends_is_limited_until_a_person_acts() {
    let mut world = World::new();
    world.worker("s", 1);
    world.time.pass(2 * MINUTE);
    for number in 10..15 {
        whole(&world, &by(By::Program, turn("s", number, 1)));
        // Neither a restart nor a clock gives a point back.
        restart(&mut world);
        world.time.set(|now| now.up_ms -= 5 * SECOND);
        world.time.pass(35 * SECOND);
    }
    let next = by(By::Program, turn("s", 20, 1));
    assert_eq!(why(&world, &next), Reason::Spent);
    // Nor does time, once all were used.
    world.time.pass(3 * HOUR);
    assert_eq!(why(&world, &next), Reason::Spent);
    assert!(
        world
            .accounts
            .refill(ACCOUNT, Some("s"), By::Program)
            .is_err()
    );
    world
        .accounts
        .refill(ACCOUNT, Some("s"), By::Person)
        .unwrap();
    world.time.pass(MINUTE);
    whole(&world, &next);
}

#[test]
fn the_account_limits_what_no_person_sends_over_all_sessions() {
    let mut few = policy();
    few.alone.account.full = 2;
    let world = World::with(few);
    world.worker("s", 1);
    world.worker("t", 2);
    world.time.pass(2 * MINUTE);
    whole(&world, &by(By::Program, turn("s", 3, 1)));
    whole(&world, &by(By::Program, turn("t", 4, 2)));
    let next = by(By::Program, turn("t", 5, 2));
    assert_eq!(why(&world, &next), Reason::Spent);
    whole(&world, &turn("t", 6, 2));
}

#[test]
fn what_nobody_asked_for_is_always_apart_and_lets_others_go_first() {
    let world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    whole(&world, &by(By::Unasked, turn("a", 3, 1)));
    let next = by(By::Unasked, turn("b", 4, 2));
    assert_eq!(why(&world, &next), Reason::Pace);
    world.time.pass(15 * SECOND);
    whole(&world, &next);
    // Somebody waits for his turn, so this one does too.
    world.time.pass(MINUTE);
    world.send(&start("c", 6)).unwrap();
    assert_eq!(why(&world, &start("d", 7)), Reason::Pace);
    world.time.pass(16 * SECOND);
    let next = by(By::Unasked, turn("a", 8, 1));
    assert_eq!(why(&world, &next), Reason::Pace);
    world.ask(&start("d", 9)).unwrap();
}

/// Enough starts an hour that some are left beside those kept for people.
fn roomy() -> World {
    let mut few = policy();
    few.limits.starts_per_hour = 12;
    World::with(few)
}

#[test]
fn the_last_five_starts_of_an_hour_are_kept_for_people() {
    let mut few = policy();
    few.limits.starts_per_hour = 7;
    few.limits.sessions_at_once = 100;
    few.limits.sessions_kept = 100;
    let world = World::with(few);
    let unasked = |number| by(By::Unasked, start("s", number));
    let notice = by(By::Unasked, turn("s", 90, 9));
    let fits = || {
        let (state, now) = (world.state(), world.time.now());
        state.notice_fits(&world.policy, &now, &notice)
    };
    let refused = |number| world.ask(&unasked(number)).unwrap_err();
    world.worker("a", 1);
    world.time.pass(10 * MINUTE);
    assert!(fits());
    world.worker("b", 2);
    world.time.pass(10 * MINUTE);
    // Two of seven are used, and only a person can start another session.
    assert!(!fits());
    assert_eq!(refused(3).why, Reason::StartsPerHour);
    // The first start has to age, `worker` took 15 s more.
    assert_eq!(refused(3).again_ms, Some(40 * MINUTE - 15 * SECOND));
    assert_eq!(
        why(&world, &by(By::Program, start("c", 4))),
        Reason::StartsPerHour
    );
    world.worker("c", 4);
    world.time.pass(10 * MINUTE);
    for (number, session) in (5..9).zip(["d", "e", "f", "g"]) {
        world.worker(session, number);
        world.time.pass(MINUTE);
    }
    assert_eq!(why(&world, &start("h", 9)), Reason::StartsPerHour);
    // Room for a person comes first, for a notice when all but one have aged.
    world.time.pass(27 * MINUTE);
    assert!(!fits());
    world.send(&start("h", 10)).unwrap();
    world.time.pass(30 * MINUTE);
    assert!(!fits());
    world.time.pass(3 * MINUTE);
    assert!(fits());
}

#[test]
fn a_notice_names_who_holds_the_places_only_if_a_place_is_all_it_lacks() {
    let world = roomy();
    let notice = by(By::Unasked, turn("s", 9, 9));
    let look = || {
        let (state, now) = (world.state(), account_authority::Clock::now(&world.time));
        (
            state.notice_fits(&world.policy, &now, &notice),
            state.notice_waits_for(&world.policy, &now, &notice),
        )
    };
    for (number, session) in ["a", "b", "c"].into_iter().enumerate() {
        world.worker(session, number as u64 + 1);
        world.time.pass(2 * MINUTE);
    }
    assert_eq!(look(), (true, Ok(vec![])));
    world.worker("d", 4);
    // Too soon after the last start: a free place would not help yet.
    assert_eq!(look(), (false, Err(Reason::Pace)));
    world.time.pass(2 * MINUTE);
    let all = ["a", "b", "c", "d"].map(str::to_owned).to_vec();
    assert_eq!(look(), (false, Ok(all)));
    // Nor would it if the starts of this hour are used up.
    let mut few = world.policy.clone();
    few.limits.starts_per_hour = 9;
    let (state, now) = (world.state(), account_authority::Clock::now(&world.time));
    assert_eq!(
        state.notice_waits_for(&few, &now, &notice),
        Err(Reason::StartsPerHour)
    );
}

#[test]
fn a_chain_that_nobody_asked_for_ends_at_its_limit() {
    let mut world = World::new();
    world.worker("a", 1);
    world.time.pass(2 * MINUTE);
    for number in 3..6 {
        world.time.pass(MINUTE);
        whole(&world, &by(By::Unasked, turn("a", number, 1)));
    }
    restart(&mut world);
    world.time.pass(2 * MINUTE);
    let next = by(By::Unasked, turn("a", 9, 1));
    assert_eq!(why(&world, &next), Reason::PersonNeeded);
    whole(&world, &turn("a", 8, 1));
    world.time.pass(MINUTE);
    whole(&world, &next);
}

#[test]
fn a_failed_session_starts_again_once_without_a_person() {
    let mut world = roomy();
    for number in 1..=2 {
        let start = by(By::Program, start("s", number));
        world.send(&start).unwrap();
        world.tell(&start, Reported::Failed);
        world.time.pass(MINUTE);
    }
    restart(&mut world);
    world.time.pass(MINUTE);
    for by_whom in [By::Program, By::Unasked] {
        let third = by(by_whom, start("s", 3));
        assert_eq!(why(&world, &third), Reason::PersonNeeded);
    }
    world.send(&start("s", 4)).unwrap();
}

#[test]
fn questions_beside_a_turn_are_rare_and_only_a_persons() {
    let mut world = World::new();
    world.worker("a", 1);
    world.worker("b", 2);
    world.time.pass(2 * MINUTE);
    let aside = |session: &str, number, worker| to(Kind::Aside, session, number, worker);
    let program = by(By::Program, aside("a", 3, 1));
    assert_eq!(why(&world, &program), Reason::PersonNeeded);
    let first = aside("a", 4, 1);
    world.send(&first).unwrap();
    world.time.pass(MINUTE);
    assert_eq!(why(&world, &aside("a", 5, 1)), Reason::Open);
    assert_eq!(why(&world, &aside("b", 5, 2)), Reason::AsideLimit);
    world.tell(&first, Reported::Failed);
    world.time.pass(3 * MINUTE);
    assert_eq!(why(&world, &aside("b", 6, 2)), Reason::AsideLimit);
    world.time.pass(2 * MINUTE);
    let second = aside("b", 7, 2);
    world.send(&second).unwrap();
    world.tell(&second, Reported::Unclear);
    // A restart forgets neither the end nor the limits.
    restart(&mut world);
    world.time.pass(10 * MINUTE);
    assert_eq!(why(&world, &aside("a", 8, 1)), Reason::AsideUnclear);
    assert!(world.accounts.aside_seen(ACCOUNT, By::Program).is_err());
    world.accounts.aside_seen(ACCOUNT, By::Person).unwrap();
    let third = aside("a", 9, 1);
    world.send(&third).unwrap();
    world.tell(&third, Reported::Ended);
    world.time.pass(10 * MINUTE);
    assert_eq!(why(&world, &aside("a", 10, 1)), Reason::AsideLimit);
    world.time.pass(HOUR);
    world.ask(&aside("a", 11, 1)).unwrap();
}

#[test]
fn a_forgotten_session_repeats_nothing() {
    let world = World::new();
    for number in 1..=9 {
        // The starts of an hour are limited.
        world.time.pass(20 * MINUTE);
        let session = format!("s{number}");
        world.worker(&session, number);
        world.tell(&start(&session, number), Reported::Ended);
    }
    assert_eq!(world.state().sessions.len(), 8);
    world.time.pass(HOUR);
    assert_eq!(why(&world, &start("s1", 1)), Reason::Repeated);
    world.ask(&start("s1", 10)).unwrap();
}

fn open_with(carried: Carried) -> World {
    let world = World::empty(policy());
    for step in steps(carried) {
        world.hand(1, step).unwrap();
    }
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    world.time.pass(11 * MINUTE);
    world
}

#[test]
fn a_handover_keeps_its_order_and_its_word() {
    let all = steps(carried());
    for at in 0..all.len() {
        for (other, step) in all.iter().enumerate() {
            let world = World::empty(policy());
            for step in &all[..at] {
                world.hand(1, step.clone()).unwrap();
            }
            let told = world.hand(1, step.clone());
            if other == at {
                assert_eq!(told, Ok(Answer::Done));
            } else if other + 1 == at {
                assert_eq!(told, Ok(Answer::Same));
            } else {
                assert!(matches!(told, Err(Failed::Refused(_))), "{at} {other}");
            }
        }
    }
    let world = World::empty(policy());
    for proof in ["one", "another"] {
        let proof = proof.to_owned();
        let first = proof == "one";
        let told = world.hand(1, Step::Disabled { proof });
        assert_eq!(told.is_ok(), first);
    }
}

type Forget = fn(&mut Carried);

#[test]
fn what_the_old_owner_did_not_tell_counts_as_the_worst() {
    // Nothing at all.
    let world = open_with(Carried::default());
    let state = world.state();
    let reasons: BTreeSet<_> = state.holds.iter().map(|it| it.reason.as_str()).collect();
    let expected = [
        "holds_not_told",
        "stop_orders_open",
        "usage_limits_not_told",
        "verification_open",
    ];
    assert_eq!(reasons, BTreeSet::from(expected));
    assert!(state.used.spent && state.aside_unclear && state.strangers);
    assert_eq!((state.starts.len(), state.asides.len()), (6, 3));
    assert!(state.logins.is_empty());

    // Each one alone.
    let without: [(Forget, Reason); 6] = [
        (|told| told.holds = None, held("holds_not_told")),
        (
            |told| told.usage_limits = None,
            held("usage_limits_not_told"),
        ),
        (
            |told| told.verification_open = None,
            held("verification_open"),
        ),
        (|told| told.stops_open = None, held("stop_orders_open")),
        (|told| told.starts_last_hour = None, Reason::StartsPerHour),
        (|told| told.logins.clear(), Reason::Login),
    ];
    for (forget, reason) in without {
        let mut told = carried();
        forget(&mut told);
        assert_eq!(why(&open_with(told), &start("s", 1)), reason);
    }

    let mut told = carried();
    told.admitted = None;
    let world = World::empty(policy());
    for step in steps(told) {
        world.hand(1, step).unwrap();
    }
    world.time.pass(MINUTE);
    let known = false;
    assert_eq!(why(&world, &start("s", 1)), Reason::NotAdmitted { known });
}

#[test]
fn a_session_of_an_old_owner_that_told_none_needs_a_person_first() {
    let mut told = carried();
    told.sessions = None;
    let world = open_with(told);
    let first = by(By::Program, start("s", 1));
    world.send(&first).unwrap();
    world.tell(&first, Reported::Began);
    world.time.pass(2 * MINUTE);
    let program = by(By::Program, turn("s", 9, 1));
    assert_eq!(why(&world, &program), Reason::Spent);
    whole(&world, &turn("s", 8, 1));
    whole(&world, &program);
}

#[test]
fn what_the_old_owner_told_goes_on_here() {
    let hold = |reason: &str, group: Option<&str>, for_ms| CarriedHold {
        reason: reason.into(),
        group: group.map(Into::into),
        for_ms,
    };
    let session = CarriedSession {
        points_used: Some(4),
        unasked: Some(2),
        failed: Some(1),
    };
    let world = open_with(Carried {
        usage_limits: Some(vec![hold("limit", Some("large"), Some(HOUR))]),
        points_used: Some(7),
        sessions: Some(BTreeMap::from([
            ("s".into(), session),
            ("untold".into(), CarriedSession::default()),
        ])),
        ..carried()
    });
    let large = in_groups(&["large"], start("s", 1));
    assert_eq!(why(&world, &large), held("limit"));
    let state = world.state();
    assert_eq!(state.sessions["s"].unasked, 2);
    assert!(!state.sessions["s"].used.spent && !state.used.spent);
    assert!(state.sessions["untold"].used.spent);
    let small = |id| in_groups(&["small"], by(By::Program, start(id, 1)));
    assert_eq!(why(&world, &small("untold")), Reason::PersonNeeded);
    world.ask(&small("s")).unwrap();

    let blocked = open_with(Carried {
        holds: Some(vec![hold("blocked", None, None)]),
        ..carried()
    });
    blocked.time.pass(1_000 * HOUR);
    assert_eq!(why(&blocked, &start("s", 1)), held("blocked"));
}

#[test]
fn an_uncertain_item_of_the_old_owner_blocks_its_session_until_it_is_settled() {
    let world = World::empty(policy());
    let mut all = steps(carried());
    let (session, id) = ("s".to_owned(), "old-1".to_owned());
    let items = vec![Item { session, id }];
    all[2] = Step::Uncertain { items };
    for step in all {
        world.hand(1, step).unwrap();
    }
    world.time.pass(11 * MINUTE);
    assert_eq!(why(&world, &start("s", 1)), Reason::Open);
    let settle = |what| {
        let report = Report {
            session: "s".into(),
            id: "old-1".into(),
            number: 0,
            what,
        };
        world.accounts.report(ACCOUNT, report)
    };
    assert_eq!(settle(Reported::NotWritten), Ok(Answer::NoMatch));
    // Other sessions go on.
    world.ask(&start("t", 2)).unwrap();
    assert_eq!(settle(Reported::Ended), Ok(Answer::Done));
    world.time.pass(MINUTE);
    world.ask(&start("s", 3)).unwrap();
}

#[test]
fn an_import_belongs_to_its_handover() {
    use account_authority::State;
    let import = |number| account_authority::Import {
        evidence: "digest".into(),
        number,
        provider: "p".into(),
        account: "a".into(),
        machine: "m".into(),
        generation: 1,
        request: "r".into(),
        version: "1".into(),
        package: "d".into(),
        identity: "i".into(),
    };
    let mut state = State {
        handover: 1,
        owner: Owner::Moving,
        steps: vec![Step::Disabled { proof: "p".into() }],
        ..State::default()
    };
    // A release from before reads every state without an import.
    let plain = String::from_utf8(state.write().unwrap()).unwrap();
    assert!(!plain.contains("imported"));
    state.imported = Some(import(1));
    let bytes = state.write().unwrap();
    assert_eq!(State::read(&bytes).unwrap(), state);
    let other = String::from_utf8(bytes).unwrap();
    let other = other.replace(r#""number":1"#, r#""number":2"#);
    assert!(State::read(other.as_bytes()).is_err());
}

#[test]
fn an_account_goes_back_only_when_nothing_is_open() {
    let world = World::new();
    world.worker("s", 1);
    assert!(world.hand(1, Step::GivenBack).is_err());
    world.tell(&start("s", 1), Reported::Ended);
    world.hand(1, Step::GivenBack).unwrap();
    world.time.pass(HOUR);
    let owner = Owner::Old;
    assert_eq!(why(&world, &start("s", 2)), Reason::Owner { owner });
    assert!(world.hand(1, Step::Enabled).is_err());
}

/// The same sign-in after a way back. Each condition alone keeps it out.
#[test]
fn a_returned_sign_in_counts_again_only_after_a_whole_new_handover() {
    use account_authority::{Import, State};
    let world = World::new();
    let rejected = Signal {
        login: Some(login(1)),
        ..signal("sign_in")
    };
    let does = |state: &State, op: Op| {
        let mut state = state.clone();
        let answer = apply(&mut state, &world.policy, &world.time.now(), &op);
        (state, answer.map_err(|it| it.why))
    };
    let enter = |state: &State| {
        let signed = login(1);
        does(state, Op::LoggedIn { login: signed })
    };
    let import = Import {
        evidence: "digest".into(),
        number: 2,
        provider: "p".into(),
        account: "a".into(),
        machine: "machine".into(),
        generation: 1,
        request: "r".into(),
        version: "1".into(),
        package: "d".into(),
        identity: "i".into(),
    };
    world.accounts.signal(ACCOUNT, rejected).unwrap();
    world.hand(1, Step::GivenBack).unwrap();
    // The second handover up to `count` steps, with or without an import.
    let again = |count: usize, import: Option<Import>| {
        let carried = Carried {
            logins: Vec::new(),
            ..carried()
        };
        let mut state = world.state();
        for step in steps(carried).into_iter().take(count) {
            let answer;
            (state, answer) = does(&state, Op::Handover { number: 2, step });
            assert_eq!(answer, Ok(Answer::Done));
        }
        state.imported = import;
        state
    };
    let late = |state: State| assert_eq!(enter(&state).1, Ok(Answer::Late), "{state:?}");
    late(world.state());
    for count in 1..5 {
        late(again(count, Some(import.clone())));
    }
    late(again(5, None));
    for change in [
        |it: &mut Import| it.generation = 2,
        |it: &mut Import| it.machine = "elsewhere".into(),
        |it: &mut Import| it.number = 1,
    ] {
        let mut other = import.clone();
        change(&mut other);
        late(again(5, Some(other)));
    }
    let whole = again(5, Some(import));
    let (signed, answer) = enter(&whole);
    assert_eq!(answer, Ok(Answer::Done));
    assert_eq!(enter(&signed).1, Ok(Answer::Same));
    // It lifts no refusal of that sign-in.
    assert!(signed.holds.iter().any(|it| it.lift == Lift::Login));
    // One that ended here, or that an older copy made unknown, stays out.
    let machine = "machine".to_owned();
    late(does(&signed, Op::LoggedOut { machine }).0);
    let mut unknown = whole.clone();
    unknown.all_anew = true;
    late(unknown);
    // The page's own sign-in route asks the rule alone, so it must hold there.
    assert!(whole.returned(&login(1)));
    let mut open = whole.clone();
    open.steps.pop();
    assert!(!open.returned(&login(1)));
    let mut lost = whole;
    lost.lost = 1;
    assert!(!lost.returned(&login(1)));
    late(lost);
}

#[test]
fn an_account_goes_back_only_when_the_old_owners_items_are_settled() {
    let world = World::empty(policy());
    let mut all = steps(carried());
    let (session, id) = ("s".to_owned(), "old-1".to_owned());
    all[2] = Step::Uncertain {
        items: vec![Item { session, id }],
    };
    for step in all {
        world.hand(1, step).unwrap();
    }
    assert!(world.hand(1, Step::GivenBack).is_err());
    assert_eq!(world.state().owner, Owner::New);
    let report = Report {
        session: "s".into(),
        id: "old-1".into(),
        number: 0,
        what: Reported::Ended,
    };
    let done = world.accounts.report(ACCOUNT, report);
    assert_eq!(done, Ok(Answer::Done));
    world.hand(1, Step::GivenBack).unwrap();
    assert_eq!(world.state().owner, Owner::Old);
}

#[test]
fn a_sign_in_of_its_own_needs_the_policy() {
    let step = Step::OwnLogin {
        approval: "written down".into(),
    };
    let world = World::empty(policy());
    assert!(world.hand(1, step.clone()).is_err());
    let mut own = policy();
    own.own_login_allowed = true;
    own.limits.turns_at_once = 2;
    let world = World::empty(own);
    world.hand(1, step).unwrap();
    world.accounts.logged_in(ACCOUNT, login(1)).unwrap();
    world.accounts.admission(ACCOUNT, Some(true)).unwrap();
    for number in 1..=3 {
        world.worker(&format!("s{number}"), number);
    }
    world.time.pass(2 * MINUTE);
    world.send(&turn("s1", 4, 1)).unwrap();
    world.send(&turn("s2", 5, 2)).unwrap();
    assert_eq!(why(&world, &turn("s3", 6, 3)), Reason::TurnsAtOnce);
}

/// Numbers that are the same each time, so a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    fn coin(&mut self) -> bool {
        self.roll(2) == 0
    }

    fn count(&mut self) -> u32 {
        u32::try_from(self.roll(9)).unwrap()
    }

    fn maybe<T>(&mut self, value: T) -> Option<T> {
        self.coin().then_some(value)
    }

    fn one<T: Clone>(&mut self, all: &[T]) -> T {
        all[usize::try_from(self.roll(all.len() as u64)).unwrap()].clone()
    }
}

fn random_extra(dice: &mut Dice) -> Extra {
    let ms = dice.roll(40) * SECOND;
    let limits = Limits {
        sessions_at_once: dice.count(),
        turns_at_once: dice.count(),
        starts_per_hour: dice.count(),
        sessions_kept: dice.count() * 2,
    };
    let points = Points {
        full: dice.count(),
        back_ms: ms,
    };
    let alone = Alone {
        session: points,
        account: points,
        recovery_gap_ms: ms,
        unasked_gap_ms: ms,
        unasked_in_row: dice.count(),
        restarts: dice.count(),
    };
    let aside = Aside {
        gap_ms: ms,
        after_failure_ms: ms,
        per_hour: dice.count(),
    };
    let rule = SignalRule {
        reason: "extra".into(),
        lift: dice.one(&[Lift::Time, Lift::Login, Lift::Person]),
        least_ms: ms,
        untold_ms: ms,
        by_group: dice.coin(),
    };
    let elsewhere = Place {
        machine: "elsewhere".into(),
        ..place()
    };
    let crashes = dice.count() + 1;
    let name = dice.one(&["sign_in", "verify", "limit", "new"]);
    Extra {
        start_gap_ms: dice.maybe(ms),
        first_start_ms: dice.maybe(ms),
        recovered_ms: dice.maybe(ms),
        brake_crashes: dice.maybe(crashes),
        brake_window_ms: dice.maybe(ms),
        limits: dice.maybe(limits),
        alone: dice.maybe(alone),
        aside: dice.maybe(aside),
        admission_needed: dice.coin(),
        confirm_needed: dice.roll(8) == 0,
        unlisted_signal_holds: dice.coin(),
        places: dice.maybe(BTreeSet::from([place(), elsewhere])),
        signals: BTreeMap::from([(name.into(), rule)]),
    }
}

/// Whatever a plugin or a setting asks for: what it lets out, the host alone
/// lets out too, and it takes no hold away.
#[test]
fn a_plugin_or_a_setting_only_makes_it_stricter() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let world = World::new();
    world.worker("s", 1);
    world.tell(&start("s", 1), Reported::Ended);
    let known = world.state();
    let mut admitted = 0;
    for _ in 0..3_000 {
        let mut host = policy();
        host.admission_needed = dice.coin();
        host.unlisted_signal_holds = dice.coin();
        let extra = random_extra(&mut dice);
        let both = host.with(&extra);
        assert_eq!(both.with(&extra), both);
        assert_eq!(both.own_login_allowed, host.own_login_allowed);
        let (mut alone, mut strict) = (known.clone(), known.clone());
        let time = world.time.clone();
        let mut now = time.now();
        for _ in 0..dice.roll(3) {
            let name = dice.one(&["sign_in", "verify", "limit", "new", "other"]);
            let signal = Signal {
                login: Some(login(1)),
                group: dice.maybe("small".into()),
                for_ms: Some(dice.roll(90) * SECOND),
                ..signal(name)
            };
            let op = Op::Signal { signal };
            apply(&mut alone, &host, &now, &op).unwrap();
            apply(&mut strict, &both, &now, &op).unwrap();
            for hold in &alone.holds {
                let covered = strict.holds.iter().any(|it| {
                    it.lift >= hold.lift
                        && (it.group.is_none() || it.group == hold.group)
                        && (it.lift != Lift::Time || it.until_day_ms >= hold.until_day_ms)
                });
                assert!(covered, "{hold:?} is not in {:?}", strict.holds);
            }
            let passed = dice.roll(60) * SECOND;
            now.up_ms += passed;
            now.day_ms += passed;
        }
        now.up_ms += dice.roll(60) * SECOND;
        let attempt = Attempt {
            by: dice.one(&[By::Person, By::Program, By::Unasked]),
            groups: dice.maybe(BTreeSet::from(["large".to_owned()])),
            ..start("s", 9)
        };
        let op = Op::Admit { attempt };
        if apply(&mut strict, &both, &now, &op).is_ok() {
            admitted += 1;
            let host = apply(&mut alone, &host, &now, &op);
            assert!(host.is_ok(), "{host:?} {extra:?}");
        }
    }
    // The comparison means something only if some get through.
    assert!(admitted > 100, "{admitted}");
}

#[test]
fn a_policy_without_a_value_is_refused() {
    let whole = serde_json::to_value(policy()).unwrap();
    for name in whole.as_object().unwrap().keys() {
        let mut part = whole.clone();
        part.as_object_mut().unwrap().remove(name);
        assert!(serde_json::from_value::<Policy>(part).is_err(), "{name}");
    }
    let mut zero = policy();
    zero.start_gap_ms = 0;
    assert_eq!(zero.check(), Err("start_gap_ms"));
}

#[test]
fn claude_safety_tests_restored_settings_do_not_reopen_an_import() {
    use account_authority::{Import, ImportGate, State};
    let world = World::new();
    let mut state = world.state();
    state.imported = Some(Import {
        evidence: "reviewed".into(),
        number: state.handover,
        provider: "p".into(),
        account: "a".into(),
        machine: "machine".into(),
        generation: 1,
        request: "r".into(),
        version: "1".into(),
        package: "d".into(),
        identity: "i".into(),
    });
    let change = |state: &mut State, op| apply(state, &world.policy, &world.time.now(), &op);
    let admission = |grant| Op::Admission {
        granted: Some(grant),
    };
    assert!(
        change(&mut state, admission(true)).is_err(),
        "pre-lock import"
    );
    state.import_gate = Some(ImportGate::Prepared);
    change(&mut state, admission(false)).unwrap();
    change(&mut state, admission(true)).unwrap();
    assert_eq!(state.import_gate, Some(ImportGate::Open));
    let opened = state.write().unwrap();
    let mut old = State::read(&opened).unwrap();
    change(&mut old, Op::Open { older: Some(100) }).unwrap();
    assert_eq!(old.owner, Owner::Unknown);
    assert!(old.imported.is_none() && old.import_gate.is_none());
    change(&mut state, Op::Open { older: None }).unwrap();
    change(&mut state, admission(true)).unwrap();
    change(&mut state, admission(false)).unwrap();
    let mut restarted = State::read(&state.write().unwrap()).unwrap();
    change(&mut restarted, Op::Open { older: None }).unwrap();
    assert!(
        change(&mut restarted, admission(true)).is_err(),
        "restored settings"
    );
    assert_ne!(restarted.admitted, Some(true));
    change(
        &mut restarted,
        Op::Handover {
            number: 1,
            step: Step::GivenBack,
        },
    )
    .unwrap();
    assert!(
        !String::from_utf8(restarted.write().unwrap())
            .unwrap()
            .contains("import_gate")
    );
}

#[test]
fn shared_provider_limits_allow_two_people_turns_on_two_places() {
    let mut far = place();
    far.machine = "far".into();
    let mut host = policy();
    host.places.insert(far.clone());
    host.limits.sessions_at_once = 2;
    host.limits.turns_at_once = 2;
    let world = World::with(host);
    world.accounts.share("second", ACCOUNT).unwrap();
    world
        .accounts
        .logged_in(
            "second",
            account_authority::Login {
                machine: far.machine.clone(),
                generation: 2,
            },
        )
        .unwrap();
    world.accounts.admission("second", Some(true)).unwrap();
    world.worker("near", 1);
    world.time.pass(MINUTE);
    for mut a in [start("other", 2), turn("near", 3, 1), turn("other", 4, 2)] {
        if a.session == "other" {
            a.place = far.clone();
            a.login = 2;
        }
        assert_eq!(world.send(&a), Ok(Sent::Written));
        world.tell(&a, Reported::Began);
    }
    world.time.pass(MINUTE);
    assert_eq!(why(&world, &start("third", 5)), Reason::SessionsAtOnce);
}
