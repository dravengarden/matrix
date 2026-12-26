use super::super::guard::{self, Limit, Zero};
use super::*;

mod storms;

const SMALL: Limit = Limit {
    points: 3,
    per_hour: 1,
};
const HOUR: i64 = 3_600_000;

#[test]
fn the_lower_limit_covers_every_claude_provider() {
    assert_eq!(
        guard::POLICY.restricted,
        crate::store::transcript_source::ANTHROPIC
    );
}

#[test]
fn a_balance_is_exact_and_no_clock_gives_more_than_it_holds() -> Result<()> {
    let dir = tempdir()?;
    let home = open(dir.path())?;
    let key = ("a", "wakes");
    let left = |now| guard::left(&home.db, key, SMALL, now);
    assert_eq!(left(0)?, 3);
    guard::take(&home.db, key, SMALL, 3, 0)?;
    assert_eq!(left(0)?, 0);
    assert_eq!(left(HOUR - 1)?, 0, "a part of a point is no point");
    assert_eq!(left(HOUR)?, 1);
    // Taking in small steps loses no part of the refill.
    for minute in 1..=60 {
        guard::take(&home.db, key, SMALL, 0, minute * HOUR / 60)?;
    }
    assert_eq!(left(HOUR)?, 1);
    // Back: no credit. Far ahead: full, not more.
    assert_eq!(left(0)?, 1);
    guard::take(&home.db, key, SMALL, 1, 0)?;
    assert_eq!(left(0)?, 0);
    assert_eq!(left(1_000 * HOUR)?, 3);
    Ok(())
}

#[test]
fn a_hold_owes_one_alarm_and_a_release_leaves_it() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let key = ("session:x", "actor:notices:x");
    let zero = |enforced| Zero {
        reason: HoldReason::Lane,
        points: 600,
        until_ms: None,
        enforced,
    };
    let owed = |home: &HomeWriter, enforced: bool| {
        let which = "told_at_ms IS NULL AND operation='notices>session' AND session_id='x'
            AND reason='lane' AND count=600";
        let sql =
            format!("SELECT count(*) FROM guard_alarms WHERE {which} AND enforced={enforced}");
        scalar(home, &sql)
    };
    guard::hold(&home.db, key, zero(false), 1)?;
    guard::hold(&home.db, key, zero(false), 2)?;
    assert_eq!((owed(&home, false), owed(&home, true)), (1, 0));
    // A note becomes a hold, and never a note again.
    guard::hold(&home.db, key, zero(true), 3)?;
    guard::hold(&home.db, key, zero(false), 4)?;
    assert_eq!((owed(&home, false), owed(&home, true)), (1, 1));
    guard::take(&home.db, key, SMALL, 3, now_ms())?;

    let held = guard::holds(&home.db)?;
    assert_eq!(held.len(), 1, "held once");
    let first = &held[0];
    assert!(first.enforced && first.until_ms.is_none());
    let held = home.release_hold(first.id)?.unwrap();
    assert_eq!(held.lane().unwrap().actor, "session:x");
    assert_eq!(guard::left(&home.db, key, SMALL, now_ms())?, 3);
    assert!(home.release_hold(first.id)?.is_none());
    // Nobody was told of either, so both are still offered and listed.
    let untold: Vec<_> = guard::untold(&home.db)?
        .iter()
        .map(|it| it.enforced)
        .collect();
    assert_eq!(untold, [false, true]);
    guard::hold(&home.db, key, zero(true), 5)?;
    drop(home);
    let home = open(dir.path())?;
    let again = guard::holds(&home.db)?;
    assert_eq!(again.len(), 1, "a restart keeps it");
    assert_ne!(again[0].id, first.id);
    assert_eq!(owed(&home, true), 2, "each hold owes a word of its own");
    Ok(())
}

/// What a turn adds.
#[derive(Clone, Copy, Default)]
struct Adds<'a> {
    to: &'a [&'a str],
    wakes: usize,
    effect: Option<&'a str>,
}

fn commit(
    home: &mut HomeWriter,
    actor: &str,
    meta: TurnMeta<'_>,
    op_id: &str,
    adds: Adds<'_>,
) -> Result<Receipt> {
    let revision = "SELECT coalesce(max(revision),0) FROM actors WHERE actor=?";
    let messages: Vec<_> = adds
        .to
        .iter()
        .map(|recipient| Message {
            recipient,
            payload: b"1",
        })
        .collect();
    let wakes: Vec<_> = (0..adds.wakes)
        .map(|_| Wake {
            at_ms: 1,
            payload: b"1",
        })
        .collect();
    let effects: Vec<_> = adds
        .effect
        .iter()
        .map(|id| EffectIntent {
            effect_id: id,
            payload: br#"{"kind":"start"}"#,
            ..INTENT
        })
        .collect();
    let expected_revision = home.db.query_row(revision, [actor], |row| row.get(0))?;
    home.commit_turn(
        &Transition {
            actor,
            op_id,
            expected_revision,
            messages: &messages,
            wakes: &wakes,
            effects: &effects,
            ..request(home.epoch()?)
        },
        TurnMeta {
            component: Some("pack"),
            ..meta
        },
    )
}

/// A direct call of `source`.
fn call(
    home: &mut HomeWriter,
    (actor, source): (&str, Source),
    op_id: &str,
    adds: Adds<'_>,
) -> Result<Receipt> {
    let meta = TurnMeta {
        source,
        ..TurnMeta::default()
    };
    commit(home, actor, meta, op_id, adds)
}

fn serve(home: &mut HomeWriter, entry: &Delivery, adds: Adds<'_>) -> Result<Receipt> {
    let meta = TurnMeta {
        delivery: Some(entry.id),
        ..TurnMeta::default()
    };
    commit(home, &entry.actor, meta, &entry.op_id, adds)
}

fn due(home: &HomeWriter) -> Result<Vec<Delivery>> {
    home.due_deliveries(now_ms(), 16)
}

fn refused<T>(result: Result<T>) -> bool {
    result.is_err_and(|error| error.is::<GuardRefused>())
}

/// Leave `left` points in a lane.
fn drain(home: &HomeWriter, actor: &str, source: &Source, left: i64) -> Result<()> {
    let limit = source.limit();
    let points = limit.points - left;
    guard::take(&home.db, (actor, &source.key()), limit, points, now_ms())?;
    Ok(())
}

fn hold(
    home: &HomeWriter,
    key: (&str, &str),
    reason: HoldReason,
    until: Option<i64>,
) -> Result<()> {
    let zero = Zero {
        reason,
        points: 1,
        until_ms: until,
        enforced: true,
    };
    guard::hold(&home.db, key, zero, now_ms())
}

const NOTHING: Adds<'static> = Adds {
    to: &[],
    wakes: 0,
    effect: None,
};

fn say<'a>(to: &'a [&'a str]) -> Adds<'a> {
    Adds { to, ..NOTHING }
}

/// `a` and `b` answer each other. Returns how often until nothing was due.
fn ping_pong(home: &mut HomeWriter, most: usize) -> Result<usize> {
    for turns in 0..most {
        let Some(entry) = due(home)?.into_iter().find(|it| it.actor != "other") else {
            return Ok(turns);
        };
        let to = if entry.actor == "a" { "b" } else { "a" };
        serve(home, &entry, say(&[to]))?;
    }
    Ok(most)
}

#[test]
fn a_loop_of_messages_stops_until_the_owner_releases_it() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    call(
        &mut home,
        ("a", Source::Host),
        "start",
        say(&["b", "other"]),
    )?;
    let (from_a, from_b) = (Source::Actor("a".into()), Source::Actor("b".into()));
    drain(&home, "b", &from_a, 10)?;
    drain(&home, "a", &from_b, 20)?;
    let turns = ping_pong(&mut home, 100)?;
    assert_eq!(turns, 20, "ten answers of b, which are paid by its lane");
    // Nothing is lost, and nobody else waits.
    let waits = due(&home)?;
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].actor, "other");
    assert_eq!(home.delivery_counts()?.pending, 2);
    let held = holds(&home.db)?;
    assert_eq!(held.len(), 1);
    assert_eq!((held[0].actor.as_str(), held[0].until_ms), ("b", None));
    assert_eq!(waiting(&home.db, "b", &held[0].source)?, 1);
    // Not by waiting, and not by starting again.
    assert!(home.due_deliveries(now_ms() + 1_000 * HOUR, 16)?.len() == 1);
    drop(home);
    let mut home = open(dir.path())?;
    assert_eq!(due(&home)?.len(), 1);
    // A person's call to the same actor goes on.
    call(&mut home, ("b", Source::Person), "ask", NOTHING)?;
    home.release_hold(held[0].id)?.unwrap();
    assert_eq!(due(&home)?.len(), 2);
    Ok(())
}

#[test]
fn a_kill_after_each_turn_gives_a_loop_nothing() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    call(&mut home, ("a", Source::Host), "start", say(&["b"]))?;
    drain(&home, "b", &Source::Actor("a".into()), 10)?;
    drain(&home, "a", &Source::Actor("b".into()), 20)?;
    let mut turns = 0;
    while ping_pong(&mut home, 1)? == 1 {
        turns += 1;
        assert!(turns < 100, "it never stops");
        drop(home);
        home = open(dir.path())?;
    }
    assert_eq!(turns, 20, "as many as without a kill");
    Ok(())
}

/// Also in a ledger that is in use with the format before this one, as every
/// ledger is when the first release with the guard starts.
#[test]
fn until_the_ledger_is_marked_the_guard_only_counts() -> Result<()> {
    for older in [None, Some(guard::POLICY.guard_floor - 1)] {
        let dir = tempdir()?;
        let mut home = open(dir.path())?;
        if let Some(older) = older {
            home.enforce_guard()?;
            home.db.execute("UPDATE ledger_use SET reader=?", [older])?;
        }
        call(&mut home, ("a", Source::Host), "start", say(&["b"]))?;
        drain(&home, "b", &Source::Actor("a".into()), 5)?;
        assert_eq!(ping_pong(&mut home, 40)?, 40, "it goes on");
        let held = holds(&home.db)?;
        assert_eq!(held.len(), 1);
        assert!(!held[0].enforced);
        assert_eq!(scalar(&home, "SELECT count(*) FROM guard_alarms"), 1);
        // The mark makes it real with the next entry.
        home.enforce_guard()?;
        assert!(ping_pong(&mut home, 40)? < 3);
        assert_eq!(scalar(&home, "SELECT count(*) FROM guard_alarms"), 2);
    }
    Ok(())
}

#[test]
fn held_entries_hide_no_others() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let names: Vec<_> = (0..20).map(|n| format!("held{n}")).collect();
    let to: Vec<_> = names.iter().map(String::as_str).collect();
    call(&mut home, ("a", Source::Host), "first", say(&to))?;
    for name in &names {
        hold(&home, (name, "actor:a"), HoldReason::Lane, None)?;
    }
    // More than one look takes. The same actors have other input too.
    call(
        &mut home,
        ("z", Source::Host),
        "second",
        say(&["free", "held3"]),
    )?;
    let seen: Vec<_> = due(&home)?.into_iter().map(|it| it.actor).collect();
    assert_eq!(seen, ["free", "held3"]);
    Ok(())
}

#[test]
fn a_refused_commit_leaves_the_entry_as_it_was() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    call(&mut home, ("a", Source::Host), "first", say(&["b"]))?;
    let entry = due(&home)?.remove(0);
    let row = "SELECT id+due_at_ms+attempts*1000+parked*100 FROM deliveries";
    let before = (counts(&home), scalar(&home, row));
    // Held after it was chosen.
    hold(&home, ("b", "actor:a"), HoldReason::Lane, None)?;
    assert!(refused(serve(&mut home, &entry, NOTHING)));
    assert_eq!((counts(&home), scalar(&home, row)), before);
    home.release_hold(1)?.unwrap();
    serve(&mut home, &entry, NOTHING)?;
    // The answer to a repeated call does not wait.
    hold(&home, ("b", "actor:a"), HoldReason::Lane, None)?;
    hold(&home, ("a", "host"), HoldReason::Lane, Some(i64::MAX))?;
    let again = Transition {
        actor: "a",
        op_id: "first",
        ..request(home.epoch()?)
    };
    assert!(home.commit(&again)?.replay);
    Ok(())
}

#[test]
fn wakes_and_reports_are_slowed_and_never_held() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    let wake = Adds {
        wakes: 1,
        ..NOTHING
    };
    call(&mut home, ("a", Source::Host), "first", wake)?;
    drain(&home, "a", &Source::Wakes, 1)?;
    let entry = due(&home)?.remove(0);
    serve(&mut home, &entry, wake)?;
    let now = now_ms();
    assert!(due(&home)?.is_empty());
    let next = home.next_delivery_after(Recipients::All, now)?.unwrap();
    // Ten a minute.
    assert!((1..=6_000).contains(&(next - now)), "{}", next - now);
    assert_eq!(home.due_deliveries(next, 16)?.len(), 1);
    assert_eq!(holds(&home.db)?[0].until_ms, Some(next));
    Ok(())
}

/// Their effects prompt, and nothing pays for that yet.
#[test]
fn automations_and_swarms_wait_for_the_owner_instead() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    for actor in ["automation:a", "swarm:s", "session:s"] {
        for source in [Source::Wakes, Source::Effects] {
            home.use_up(actor, source)?;
        }
    }
    let waits = |actor: &str| -> Result<Vec<bool>> {
        let held = holds(&home.db)?.into_iter();
        let held = held.filter(|hold| hold.actor == actor);
        Ok(held.map(|hold| hold.until_ms.is_none()).collect())
    };
    assert_eq!(waits("automation:a")?, [true, true]);
    assert_eq!(waits("swarm:s")?, [true, true]);
    assert_eq!(waits("session:s")?, [false, false]);
    Ok(())
}

#[test]
fn an_outcome_is_stored_whatever_its_lane_says() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    let effect = Adds {
        effect: Some("send"),
        ..NOTHING
    };
    call(&mut home, ("user", Source::Host), "first", effect)?;
    drain(&home, "user", &Source::Effects, 0)?;
    hold(
        &home,
        ("user", "effects"),
        HoldReason::Lane,
        Some(now_ms() + HOUR),
    )?;
    hold(&home, ("", "home"), HoldReason::Home, Some(now_ms() + HOUR))?;
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    home.complete_with_report(&attempt, EffectOutcome::Applied, 0, b"{}")?;
    assert_eq!(home.delivery_counts()?.pending, 1, "its report waits");
    assert!(due(&home)?.is_empty());
    let until = holds(&home.db)?[0].until_ms.unwrap();
    assert_eq!(
        home.due_deliveries(until, 16)?.len(),
        1,
        "the Home is not asked"
    );
    Ok(())
}

#[test]
fn an_outcome_is_paid_and_slows_the_next_ones() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    let effect = Adds {
        effect: Some("send"),
        ..NOTHING
    };
    call(&mut home, ("user", Source::Host), "first", effect)?;
    drain(&home, "user", &Source::Effects, 1)?;
    assert!(holds(&home.db)?.is_empty());
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    home.complete_with_report(&attempt, EffectOutcome::Applied, 0, b"{}")?;
    let held = holds(&home.db)?;
    assert_eq!(held.len(), 1);
    let lane = held[0].lane().unwrap();
    assert_eq!(
        (lane.actor.as_str(), lane.source),
        ("user", Source::Effects)
    );
    assert!(held[0].until_ms.is_some(), "slowed, not held");
    Ok(())
}

#[test]
fn a_held_receiver_stops_no_row_of_core() -> Result<()> {
    struct Notes;
    impl CoreTables for Notes {
        const NAME: &'static str = "notes";
        const STEPS: &'static [&'static str] =
            &["CREATE TABLE core_notes_rows (body TEXT NOT NULL) STRICT"];
    }
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Notes>()?;
    home.enforce_guard()?;
    drain(&home, "user", &Source::Core, 1)?;
    let send = |home: &mut HomeWriter| {
        home.core::<Notes, _>(|tx| {
            tx.execute("INSERT INTO core_notes_rows VALUES('text')", [])?;
            tx.send(&CoreMessage {
                owner_scope: AUTH.owner_scope,
                component: "pack",
                recipient: "user",
                payload: b"1",
            })
        })
    };
    assert_eq!(send(&mut home)?, CoreSent::Queued);
    assert_eq!(send(&mut home)?, CoreSent::Held);
    assert_eq!(home.delivery_counts()?.pending, 1);
    assert_eq!(scalar(&home, "SELECT count(*) FROM core_notes_rows"), 2);
    Ok(())
}

#[test]
fn the_limits_of_the_home_let_persons_and_known_actors_pass() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let both = Adds {
        to: &["known", "new"],
        wakes: 1,
        effect: None,
    };
    call(&mut home, ("known", Source::Host), "first", NOTHING)?;
    call(&mut home, ("a", Source::Host), "second", both)?;
    let seen = |home: &HomeWriter| -> Result<Vec<String>> {
        Ok(due(home)?.into_iter().map(|it| it.actor).collect())
    };
    let chosen = due(&home)?;
    assert_eq!(seen(&home)?, ["known", "new", "a"]);
    hold(&home, ("", "new_actors"), HoldReason::NewActors, None)?;
    assert_eq!(seen(&home)?, ["known", "a"]);
    assert!(refused(serve(&mut home, &chosen[1], NOTHING)));
    call(&mut home, ("made", Source::Host), "third", NOTHING)?;

    hold(&home, ("", "home"), HoldReason::Home, Some(now_ms() + HOUR))?;
    assert!(seen(&home)?.is_empty());
    assert!(refused(serve(&mut home, &chosen[0], NOTHING)));
    call(&mut home, ("a", Source::Person), "fourth", NOTHING)?;
    call(&mut home, ("a", Source::Host), "fifth", NOTHING)?;
    let home_used = "SELECT used/3600000 FROM guard_balances WHERE actor='' AND source='home'";
    let before = scalar(&home, home_used);
    call(&mut home, ("a", Source::Person), "sixth", both)?;
    assert!(
        scalar(&home, home_used) <= before,
        "persons do not use it up"
    );
    Ok(())
}

#[test]
fn a_chain_of_new_actors_stops() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    let limit = Limit {
        points: 500,
        per_hour: 600,
    };
    guard::take(&home.db, ("", "new_actors"), limit, 490, now_ms())?;
    call(&mut home, ("n0", Source::Host), "first", say(&["n1"]))?;
    // Each has a lane of its own, so no lane ever runs out.
    let mut made = 0;
    while let Some(entry) = due(&home)?.pop() {
        made += 1;
        assert!(made < 50);
        serve(&mut home, &entry, say(&[&format!("n{}", made + 1)]))?;
    }
    assert_eq!(made, 10);
    let held = holds(&home.db)?;
    assert_eq!(
        (held[0].reason, held[0].until_ms),
        (HoldReason::NewActors, None)
    );
    Ok(())
}

#[test]
fn a_turn_that_adds_nothing_is_free_and_one_that_adds_too_much_fails() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    call(&mut home, ("a", Source::Host), "first", say(&["b"]))?;
    let entry = due(&home)?.remove(0);
    let balances = "SELECT count(*) FROM guard_balances WHERE actor='b'";
    let flood = Adds {
        wakes: 1_001,
        ..NOTHING
    };
    let before = counts(&home);
    let error = serve(&mut home, &entry, flood).unwrap_err();
    assert!(!error.is::<GuardRefused>(), "its own failure");
    assert_eq!((counts(&home), scalar(&home, balances)), (before, 0));
    serve(&mut home, &entry, NOTHING)?;
    assert_eq!(scalar(&home, balances), 0);
    Ok(())
}

struct Prompts;

impl CoreTables for Prompts {
    const NAME: &'static str = "prompts";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_prompts_rows (id TEXT) STRICT"];
}

fn payer(session: &str, provider: &str) -> PromptPayer {
    let account = (provider.to_owned(), "account".to_owned());
    PromptPayer::new(format!("session:{session}"), Some(account))
}

/// How many automatic prompts leave before they wait.
fn leave(home: &mut HomeWriter, payers: &[PromptPayer], name: &str) -> Result<usize> {
    let mut left = 0;
    for payer in payers.iter().cycle() {
        let effect = format!("{name}{left}");
        match home.core::<Prompts, _>(|tx| tx.pay_prompt(&effect, payer)) {
            Err(error) if error.is::<GuardRefused>() => break,
            paid => paid?,
        }
        left += 1;
        assert!(left < 100);
    }
    Ok(left)
}

#[test]
fn automatic_prompts_wait_for_the_owner_by_session_and_account() -> Result<()> {
    for (provider, account) in [("codex", 60), ("claude-code", 50)] {
        let dir = tempdir()?;
        let mut home = open(dir.path())?;
        home.install_core::<Prompts>()?;
        home.enforce_guard()?;
        let one = [payer("one", provider)];
        assert_eq!(leave(&mut home, &one, "a")?, 40);
        let two = [payer("two", provider), payer("three", provider)];
        assert_eq!(leave(&mut home, &two, "b")?, account - 40);
        let other = payer("four", "another");
        assert!(!prompts_held(&home.db, &other)?);
        assert!(prompts_held(&home.db, &payer("four", provider))?);
        // A restart changes nothing, and time does not either.
        drop(home);
        let mut home = open(dir.path())?;
        home.install_core::<Prompts>()?;
        assert_eq!(leave(&mut home, &one, "c")?, 0);
        let held = holds(&home.db)?;
        assert_eq!(held.len(), 2);
        assert!(held.iter().all(|hold| hold.until_ms.is_none()));
        assert!(held.iter().all(|hold| hold.reason == HoldReason::Prompts));
        let ids: Vec<_> = held.iter().map(|hold| hold.id).collect();
        assert_eq!(home.release_prompts(&other, &ids)?, 0, "of somebody else");
        assert_eq!(home.release_prompts(&one[0], &ids)?, 2);
        assert_eq!(home.release_prompts(&one[0], &ids)?, 0, "twice is once");
        // They go on one after another, also after the last one before the release, and
        // none is left behind.
        assert_eq!(leave(&mut home, &one, "at once")?, 0);
        earlier(&home, 30_000)?;
        assert!(prompt_holds(&home.db, &one[0])?.is_empty());
        let mut went = 0;
        while leave(&mut home, &one, &format!("d{went}-"))? == 1 {
            went += 1;
            earlier(&home, 30_000)?;
        }
        // The 40, and what became free in these 22 minutes.
        assert_eq!(went, 44);
        assert_eq!(prompt_holds(&home.db, &one[0])?.len(), 1);
    }
    Ok(())
}

/// Each balance is this much older.
fn earlier(home: &HomeWriter, ms: i64) -> Result<()> {
    let sql =
        "UPDATE guard_balances SET at_ms=at_ms-? WHERE source IN ('prompts','left','released')";
    home.db.execute(sql, [ms])?;
    Ok(())
}

/// The sessions of an account wait together, and would all find the way free at once.
#[test]
fn released_sessions_of_an_account_do_not_send_together() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    let all = ["one", "two", "three"].map(|id| payer(id, "codex"));
    assert_eq!(leave(&mut home, &all, "a")?, 60);
    let held = prompt_holds(&home.db, &all[0])?;
    assert_eq!(held.len(), 1, "of the account");
    // Without a release nothing is spaced.
    let other = [payer("four", "another"), payer("five", "another")];
    assert_eq!(leave(&mut home, &other, "b")?, 60);
    assert_eq!(home.release_prompts(&all[1], &[held[0].id])?, 1);
    let went = |home: &mut HomeWriter, name: &str| -> Result<usize> {
        let mut went = 0;
        for payer in &all {
            went += usize::from(
                leave(home, std::slice::from_ref(payer), &format!("{name}{went}"))? > 0,
            );
        }
        Ok(went)
    };
    earlier(&home, 30_000)?;
    assert_eq!(went(&mut home, "c")?, 1);
    // A restart is no way around it.
    drop(home);
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    assert_eq!(went(&mut home, "d")?, 0);
    earlier(&home, 30_000)?;
    assert_eq!(went(&mut home, "e")?, 1);
    Ok(())
}

#[test]
fn a_prompt_that_was_not_sent_is_paid_back_once() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    let payer = payer("one", "codex");
    let used = |home: &HomeWriter| {
        // A part of the first point has come back by now.
        let sql = "SELECT max((used+3599999)/3600000) FROM guard_balances WHERE source='prompts'";
        scalar(home, sql)
    };
    home.core::<Prompts, _>(|tx| tx.pay_prompt("a", &payer))?;
    home.core::<Prompts, _>(|tx| tx.pay_prompt("b", &payer))?;
    assert_eq!(used(&home), 2);
    // The commit that sends it fails: nothing is paid.
    let failed = home.core::<Prompts, ()>(|tx| {
        tx.pay_prompt("c", &payer)?;
        anyhow::bail!("another reason")
    });
    assert!(failed.is_err());
    assert_eq!(used(&home), 2);
    for _ in 0..3 {
        home.core::<Prompts, _>(|tx| tx.prompt_ended("a", true))?;
    }
    assert_eq!(used(&home), 1);
    home.core::<Prompts, _>(|tx| tx.prompt_ended("b", false))?;
    home.core::<Prompts, _>(|tx| tx.prompt_ended("b", true))?;
    assert_eq!(used(&home), 1);
    Ok(())
}

/// The first prompt after a release certainly did not arrive, so its point is back and
/// nothing is used. The next one still waits for its time, also after a restart.
#[test]
fn a_refund_and_a_restart_forget_no_departure() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    let (one, two) = (payer("one", "codex"), payer("two", "codex"));
    // The hold of the account, whose balance the release empties.
    assert_eq!(leave(&mut home, &[one.clone(), two.clone()], "a")?, 60);
    let held = prompt_holds(&home.db, &one)?;
    assert_eq!(home.release_prompts(&one, &[held[0].id])?, 1);
    earlier(&home, 30_000)?;
    assert!(one_leaves(&mut home, &one, "b")?);
    home.core::<Prompts, _>(|tx| tx.prompt_ended("b", true))?;
    let used = "SELECT max(used) FROM guard_balances
        WHERE source='prompts' AND actor LIKE 'account:%'";
    assert_eq!(scalar(&home, used), 0);
    assert!(!one_leaves(&mut home, &two, "c")?, "after the refund");
    drop(home);
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    assert!(!one_leaves(&mut home, &two, "c")?, "after the restart");
    earlier(&home, 29_000)?;
    assert!(!one_leaves(&mut home, &two, "c")?, "too early");
    earlier(&home, 1_000)?;
    assert!(one_leaves(&mut home, &two, "c")?);
    Ok(())
}

/// How long ago the last prompt left, and what a clock that was put back shows.
fn shift(home: &HomeWriter, ms: i64) -> Result<()> {
    earlier(home, -ms)?;
    let sql = "UPDATE guard_clock SET at_ms=at_ms+?";
    home.db.execute(sql, [ms])?;
    Ok(())
}

fn one_leaves(home: &mut HomeWriter, payer: &PromptPayer, effect: &str) -> Result<bool> {
    match home.core::<Prompts, _>(|tx| tx.pay_prompt(effect, payer)) {
        Err(error) if error.is::<GuardRefused>() => Ok(false),
        paid => paid.map(|()| true),
    }
}

/// The session was at its limit, its account was not. The others of the account leave
/// one after another too, and a clock that is put back is no way around it.
#[test]
fn a_released_session_spaces_its_whole_account_whatever_the_clock_does() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    let (one, two) = (payer("one", "codex"), payer("two", "codex"));
    assert_eq!(leave(&mut home, std::slice::from_ref(&one), "a")?, 40);
    let held = prompt_holds(&home.db, &one)?;
    assert!(prompt_holds(&home.db, &two)?.is_empty());
    assert_eq!(home.release_prompts(&one, &[held[0].id])?, 1);
    earlier(&home, 30_000)?;
    assert!(one_leaves(&mut home, &one, "b")?);
    assert!(!one_leaves(&mut home, &two, "c")?, "at once");
    // The clock goes back by a little, and by more than the hour of the release.
    for back in [31_000, 2 * HOUR] {
        shift(&home, back)?;
        assert!(!one_leaves(&mut home, &two, "d")?, "back by {back}");
    }
    shift(&home, -2 * HOUR - 31_000)?;
    earlier(&home, 30_000)?;
    assert!(one_leaves(&mut home, &two, "e")?);
    // The account of the released session keeps what it has used.
    let used = "SELECT (used+3599999)/3600000 FROM guard_balances
        WHERE source='prompts' AND actor LIKE 'account:%'";
    assert!(scalar(&home, used) > 40);
    Ok(())
}

/// An hour that was paid out once is not paid out again when the clock goes back and
/// returns, however often.
#[test]
fn a_clock_that_goes_back_and_returns_gives_nothing() -> Result<()> {
    let dir = tempdir()?;
    let home = open(dir.path())?;
    let key = ("a", "host");
    let limit = Limit {
        points: 100,
        per_hour: 10,
    };
    let at = 10 * HOUR;
    guard::take(&home.db, key, limit, 50, at)?;
    for n in 1..=5 {
        guard::take(&home.db, key, limit, 1, at - HOUR)?;
        assert_eq!(guard::left(&home.db, key, limit, at)?, 50 - n);
    }
    // Nor a balance that is new since the clock went back.
    let new = ("b", "host");
    guard::take(&home.db, new, limit, 50, at - HOUR)?;
    assert_eq!(guard::left(&home.db, new, limit, at)?, 50);
    assert_eq!(guard::left(&home.db, new, limit, at + HOUR)?, 60);
    Ok(())
}

/// The owner released the account, and others use it since. What an old prompt paid is
/// not theirs.
#[test]
fn a_late_refund_gives_a_new_balance_nothing() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    let all = ["one", "two"].map(|id| payer(id, "codex"));
    assert_eq!(leave(&mut home, &all, "old")?, 60);
    let held = prompt_holds(&home.db, &all[0])?;
    assert_eq!(home.release_prompts(&all[0], &[held[0].id])?, 1);
    earlier(&home, 30_000)?;
    let third = payer("three", "codex");
    assert!(one_leaves(&mut home, &third, "new")?);
    let used = |home: &HomeWriter, of: &str| {
        let sql = format!(
            "SELECT (used+3599999)/3600000 FROM guard_balances
             WHERE source='prompts' AND actor LIKE '{of}'"
        );
        scalar(home, &sql)
    };
    let before = used(&home, "session:one");
    for n in 0..10 {
        home.core::<Prompts, _>(|tx| tx.prompt_ended(&format!("old{n}"), true))?;
    }
    assert_eq!(used(&home, "account:%"), 1);
    // The session was not released, so its own point comes back.
    assert_eq!(used(&home, "session:one"), before - 5);
    Ok(())
}

/// The list of all holds ends somewhere. That hides none from its owner.
#[test]
fn a_thousand_other_holds_do_not_hide_that_of_a_session() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    home.db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
         INSERT INTO guard_holds(actor,source,reason,points,held_at_ms,until_ms,enforced)
         SELECT 'x'||i,'wakes','lane',1,1,NULL,1 FROM n",
        [],
    )?;
    let one = payer("one", "codex");
    assert_eq!(leave(&mut home, std::slice::from_ref(&one), "a")?, 40);
    let held = prompt_holds(&home.db, &one)?;
    assert_eq!(held.len(), 1);
    // The operator has no way to release it.
    let refused = home.release_hold(held[0].id).unwrap_err();
    assert!(refused.is::<guard::OwnerReleases>());
    assert_eq!(prompt_holds(&home.db, &one)?.len(), 1);
    assert_eq!(home.release_prompts(&one, &[held[0].id])?, 1);
    Ok(())
}

/// The new session is on an account that is held already. The hold of the old one goes
/// along all the same, because that of the account can end alone.
#[test]
fn a_hold_goes_along_beside_that_of_the_account() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    let old = payer("old", "other");
    assert_eq!(leave(&mut home, std::slice::from_ref(&old), "a")?, 40);
    let others = ["one", "two"].map(|id| payer(id, "codex"));
    assert_eq!(leave(&mut home, &others, "b")?, 60);
    let new = payer("new", "codex");
    let of_account = prompt_holds(&home.db, &new)?;
    assert_eq!(of_account.len(), 1);
    assert!(guard::only_held_before(&home.db, &old, &new)?);
    home.core::<Prompts, _>(|tx| tx.keep_prompts_held(&new))?;
    assert_eq!(home.release_prompts(&others[0], &[of_account[0].id])?, 1);
    let left = prompt_holds(&home.db, &new)?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].actor, "session:new");
    assert!(!one_leaves(&mut home, &new, "c")?);
    // A hold that both have needs no second one.
    let all = ["three", "four", "five"].map(|id| payer(id, "third"));
    assert_eq!(leave(&mut home, &all[..2], "d")?, 60);
    assert_eq!(prompt_holds(&home.db, &all[2])?.len(), 1);
    assert!(!guard::only_held_before(&home.db, &all[0], &all[2])?);
    Ok(())
}

/// Held prompts come to a new session. They wait there until the owner releases them,
/// and one hold is enough.
#[test]
fn a_hold_goes_along_to_another_session() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Prompts>()?;
    home.enforce_guard()?;
    let new = payer("new", "codex");
    for _ in 0..2 {
        home.core::<Prompts, _>(|tx| tx.keep_prompts_held(&new))?;
    }
    assert!(!one_leaves(&mut home, &new, "a")?);
    let held = prompt_holds(&home.db, &new)?;
    assert_eq!(held.len(), 1);
    assert_eq!(home.release_prompts(&new, &[held[0].id])?, 1);
    assert!(one_leaves(&mut home, &new, "b")?);
    Ok(())
}
