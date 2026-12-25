//! Whole storms and a recorded load, with the real accounts and a clock of their own.
use std::collections::BTreeMap;

use anyhow::Context as _;

use super::*;

const MINUTE: i64 = 60_000;

/// 5,000 messages wait. Taking one adds nothing, so it is free, whatever waits.
#[test]
fn a_long_queue_that_adds_nothing_is_served_to_its_end() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let to = vec!["b"; 1_000];
    for n in 0..5 {
        call(
            &mut home,
            ("a", Source::Host),
            &format!("fill{n}"),
            say(&to),
        )?;
    }
    // What made them is paid, and noted at most: the mark comes only now.
    home.db
        .execute_batch("DELETE FROM guard_balances; DELETE FROM guard_holds")?;
    home.enforce_guard()?;
    let mut served = 0;
    loop {
        let entries = due(&home)?;
        if entries.is_empty() {
            break;
        }
        for entry in entries {
            serve(&mut home, &entry, NOTHING)?;
            served += 1;
        }
    }
    assert_eq!(served, 5_000);
    // Only that `b` was a new actor.
    let paid = "SELECT count(*) FROM guard_balances WHERE actor<>''";
    assert_eq!(scalar(&home, paid), 0);
    assert!(holds(&home.db)?.is_empty());
    Ok(())
}

/// What one turn adds, as it was at `at`.
struct Turned {
    at: i64,
    actor: String,
    /// `None`: an automatic prompt that leaves. `actor` is its session or account.
    source: Option<Source>,
    points: i64,
    /// A message made this actor.
    new: bool,
}

#[derive(Default)]
struct Replayed {
    /// Each hold as it was made: when, its reason and what goes on by itself.
    holds: Vec<(i64, String, bool)>,
    /// The most that was used of a balance, in percent, by source.
    most: BTreeMap<String, i64>,
}

/// Pay for `turns` in a new Home, each one `load` times.
fn replay(turns: &[Turned], load: i64) -> Result<Replayed> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.enforce_guard()?;
    let tx = home.db.unchecked_transaction()?;
    let (mut seen, mut last) = (Replayed::default(), 0);
    for turn in turns {
        let to = turn.actor.split(':').next().unwrap_or_default();
        let mut used = Vec::new();
        if let Some(source) = turn.source.clone() {
            let (limit, key) = (source.limit(), source.key());
            let actor = turn.actor.clone();
            let lane = guard::Lane { actor, source };
            guard::pay(&tx, &lane, turn.points * load, turn.at)?;
            if turn.new {
                guard::made_actor(&tx, turn.at)?;
            }
            let left = guard::left(&tx, (&turn.actor, &key), limit, turn.at)?;
            let percent = (limit.points - left) * 100 / limit.points;
            used.push((format!("{}>{to}", lane.source.kind()), percent));
            used.push(("home".into(), guard::home_percent(&tx, turn.at)?));
        } else {
            for _ in 0..load {
                guard::prompts::charge(&tx, &turn.actor, turn.at)?;
            }
            let whose = turn.actor.split('/').next().unwrap_or_default();
            let whose = whose.strip_prefix("account:").unwrap_or(to);
            let percent = guard::prompts::percent(&tx, &turn.actor, turn.at)?;
            used.push((format!("prompts of {whose}"), percent));
        }
        for (kind, percent) in used {
            let most = seen.most.entry(kind).or_default();
            *most = percent.max(*most);
        }
        for hold in holds(&tx)? {
            if hold.id <= last {
                continue;
            }
            last = hold.id;
            let reason = format!("{}/{}", hold.reason.as_str(), hold.source);
            seen.holds.push((turn.at, reason, hold.until_ms.is_some()));
        }
    }
    Ok(seen)
}

/// The loop that was found: `a` tells `b`, `b` refuses, and `a` asks again after `every`.
fn found_loop(every: i64, rounds: i64) -> Vec<Turned> {
    let turned = |at, actor: &str, source| Turned {
        at,
        actor: actor.to_owned(),
        source: Some(source),
        points: 1,
        new: false,
    };
    let (a, b) = (|| Source::Actor("a".into()), || Source::Actor("b".into()));
    let round = |n| {
        let at = n * every;
        // The wake sends, the message is answered, and the answer sets a wake.
        [
            turned(at, "a", Source::Wakes),
            turned(at, "b", a()),
            turned(at, "a", b()),
        ]
    };
    (0..rounds).flat_map(round).collect()
}

/// The loop is held for the owner in its fast form and with a wait of 2 s. Its lanes
/// are the only ones, and each owes one alarm.
#[test]
fn the_known_loop_is_held_fast_and_slow() -> Result<()> {
    for (every, most) in [(25, MINUTE), (2_000, 30 * MINUTE)] {
        let seen = replay(&found_loop(every, 40 * MINUTE / every.max(100)), 1)?;
        let held: Vec<_> = seen.holds.iter().filter(|(.., again)| !again).collect();
        assert_eq!(held.len(), 2, "both directions: {held:?}");
        assert!(held[0].0 < most, "{every}: held after {} ms", held[0].0);
        assert!(
            held.iter()
                .all(|(_, reason, _)| reason.starts_with("lane/actor:"))
        );
    }
    Ok(())
}

/// With the fix of that loop it asks each 5 minutes. That is no storm: nothing is held
/// or slowed, however long it goes on. Only the hourly report could tell.
#[test]
fn a_loop_that_asks_every_five_minutes_is_not_held() -> Result<()> {
    let seen = replay(&found_loop(5 * MINUTE, 12 * 24 * 7), 2)?;
    assert!(seen.holds.is_empty(), "{:?}", seen.holds);
    Ok(())
}

/// At most so many points an hour go through a slowed lane, whoever asks and however
/// often. The first hour also has what the lane held at its start.
#[test]
fn a_slowed_lane_adds_no_more_than_its_refill() -> Result<()> {
    for (source, size, hour) in [
        (Source::Wakes, 600, 600),
        (Source::Effects, 3_000, 1_800),
        (Source::Host, 3_000, 1_800),
        (Source::Agent, 600, 300),
        (Source::Core, 600, 300),
        (Source::Person, 3_000, 3_600),
    ] {
        let dir = tempdir()?;
        let mut home = open(dir.path())?;
        home.enforce_guard()?;
        let lane = guard::Lane {
            actor: "a".into(),
            source,
        };
        let tx = home.db.unchecked_transaction()?;
        let mut added = [0_i64; 3];
        for at in (0..3 * HOUR).step_by(500) {
            let mut waits = tx.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM guard_holds WHERE actor='a' AND until_ms>?)",
            )?;
            if !waits.query_row([at], |row| row.get::<_, bool>(0))? {
                guard::pay(&tx, &lane, 1, at)?;
                added[usize::try_from(at / HOUR)?] += 1;
            }
        }
        let key = lane.source.key();
        assert!((size..=size + hour).contains(&added[0]), "{key}: {added:?}");
        for later in &added[1..] {
            assert!((hour - 2..=hour + 1).contains(later), "{key}: {added:?}");
        }
    }
    Ok(())
}

/// The recorded load of a real Home at `GUARD_REPLAY_LOAD` times its size causes no hold.
/// The file has numbers only: `tools/guard-replay.py` makes it from a copy of a ledger,
/// and `tools/guard-load.py` from the sessions of a main Store.
#[test]
#[ignore = "needs a recorded load in GUARD_REPLAY"]
fn a_recorded_load_causes_no_hold() -> Result<()> {
    let load = std::env::var("GUARD_REPLAY_LOAD").map_or(Ok(2), |load| load.parse())?;
    let file = std::fs::read_to_string(std::env::var("GUARD_REPLAY")?)?;
    let turns = file.lines().map(|line| {
        let cells: Vec<_> = line.split('\t').collect();
        let [at, actor, source, points, new] = cells[..] else {
            anyhow::bail!("not a recorded turn")
        };
        Ok(Turned {
            at: at.parse()?,
            actor: actor.to_owned(),
            source: if source == "prompts" {
                None
            } else {
                Some(Source::parse(source).context("an unknown source")?)
            },
            points: points.parse()?,
            new: new == "1",
        })
    });
    let turns = turns.collect::<Result<Vec<_>>>()?;
    let seen = replay(&turns, load)?;
    let first = turns.first().map_or(0, |turn| turn.at);
    println!("REPLAY {} turns, load {load}: {:?}", turns.len(), seen.most);
    for (at, reason, again) in &seen.holds {
        println!(
            "REPLAY hold {reason} after {} s, by itself {again}",
            (at - first) / 1_000
        );
    }
    assert!(seen.holds.is_empty(), "{} holds", seen.holds.len());
    Ok(())
}
