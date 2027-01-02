//! The real policies: `host/accounts/<plugin>.json` is what the host says, whole
//! and valid. `plugins/<plugin>/account.json` is what the plugin asks for, and
//! may only be stricter. Without a file of the host a plugin has no account.
//!
//! No place and no sign-in is in the repository. The host adds those to its
//! policy for each account, from its private configuration.
mod common;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use account_authority::{Alone, By, Extra, Points, Policy, Reason};
use common::{ACCOUNT, HOUR, MINUTE, World, place, signal, start};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Values {
    /// Plugins that must have no policy.
    refused: BTreeSet<String>,
    /// Where each value of each policy comes from.
    marks: BTreeMap<String, BTreeMap<String, Mark>>,
}

#[derive(Deserialize)]
enum Mark {
    #[serde(rename = "old value")]
    Old,
    #[serde(rename = "our choice")]
    Ours,
}

fn next() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read<T: serde::de::DeserializeOwned>(path: &str) -> T {
    let text = fs::read_to_string(next().join(path)).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn names(dir: &str) -> Vec<String> {
    let entries = fs::read_dir(next().join(dir)).unwrap();
    let name = |entry: std::io::Result<fs::DirEntry>| entry.unwrap().file_name();
    entries.map(|it| name(it).into_string().unwrap()).collect()
}

fn hosts() -> BTreeMap<String, Policy> {
    let files = names("host/accounts").into_iter();
    let read = |file: String| {
        let policy = read(&format!("host/accounts/{file}"));
        (file.strip_suffix(".json").unwrap().into(), policy)
    };
    files.map(read).collect()
}

/// A subscription of its own has other numbers than an imported one, and the
/// same plugin.
fn files(name: &str) -> (&str, &str) {
    match name {
        "claude-own" => ("claude-code", "account-own.json"),
        name => (name, "account.json"),
    }
}

fn plugin(name: &str) -> Extra {
    let (plugin, file) = files(name);
    read(&format!("plugins/{plugin}/{file}"))
}

/// The values of `extra` that would be looser than the host's. They change
/// nothing, but whoever reads the file would believe them.
fn looser(host: &Policy, extra: &Extra) -> Vec<&'static str> {
    let mut found = Vec::new();
    let mut need = |name, fits: bool| {
        if !fits {
            found.push(name);
        }
    };
    let longer = |mine: Option<u64>, host| mine.is_none_or(|mine| mine >= host);
    need(
        "start_gap_ms",
        longer(extra.start_gap_ms, host.start_gap_ms),
    );
    need(
        "first_start_ms",
        longer(extra.first_start_ms, host.first_start_ms),
    );
    need(
        "recovered_ms",
        longer(extra.recovered_ms, host.recovered_ms),
    );
    need(
        "brake_window_ms",
        longer(extra.brake_window_ms, host.brake_window_ms),
    );
    let crashes = extra
        .brake_crashes
        .is_none_or(|it| it <= host.brake_crashes);
    need("brake_crashes", crashes);
    if let Some(mine) = extra.limits {
        let host = host.limits;
        need(
            "limits.sessions_at_once",
            mine.sessions_at_once <= host.sessions_at_once,
        );
        need(
            "limits.turns_at_once",
            mine.turns_at_once <= host.turns_at_once,
        );
        need(
            "limits.starts_per_hour",
            mine.starts_per_hour <= host.starts_per_hour,
        );
        need(
            "limits.sessions_kept",
            mine.sessions_kept <= host.sessions_kept,
        );
    }
    if let Some(mine) = extra.alone {
        let host: Alone = host.alone;
        let fits =
            |mine: Points, host: Points| mine.full <= host.full && mine.back_ms >= host.back_ms;
        need("alone.session", fits(mine.session, host.session));
        need("alone.account", fits(mine.account, host.account));
        need(
            "alone.recovery_gap_ms",
            mine.recovery_gap_ms >= host.recovery_gap_ms,
        );
        need(
            "alone.unasked_gap_ms",
            mine.unasked_gap_ms >= host.unasked_gap_ms,
        );
        need(
            "alone.unasked_in_row",
            mine.unasked_in_row <= host.unasked_in_row,
        );
        need("alone.restarts", mine.restarts <= host.restarts);
    }
    if let Some(mine) = extra.aside {
        let host = host.aside;
        need("aside.gap_ms", mine.gap_ms >= host.gap_ms);
        need(
            "aside.after_failure_ms",
            mine.after_failure_ms >= host.after_failure_ms,
        );
        need("aside.per_hour", mine.per_hour <= host.per_hour);
    }
    need(
        "admission_needed",
        extra.admission_needed || !host.admission_needed,
    );
    need(
        "confirm_needed",
        extra.confirm_needed || !host.confirm_needed,
    );
    let unlisted = extra.unlisted_signal_holds || !host.unlisted_signal_holds;
    need("unlisted_signal_holds", unlisted);
    let listed = |(name, rules): (&String, &Vec<_>)| {
        extra
            .signals
            .get(name)
            .is_some_and(|mine| rules.contains(mine))
    };
    need("signals", host.signals.iter().all(listed));
    // A place belongs to an account, never to a plugin.
    need("places", extra.places.is_none());
    found
}

#[test]
fn each_policy_of_the_host_is_whole_and_opens_nothing_by_itself() {
    let hosts = hosts();
    assert!(!hosts.is_empty());
    for (name, policy) in hosts {
        assert_eq!(policy.check(), Ok(()), "{name}");
        assert!(policy.unlisted_signal_holds, "{name}: an unknown refusal");
        assert!(policy.places.is_empty(), "{name}: a place");
        assert!(!policy.own_login_allowed, "{name}: a sign-in");
        let limits = policy.limits;
        if matches!(
            name.as_str(),
            "grok"
                | "matrix-pi-openai"
                | "codex-deepseek"
                | "deepseek-harness"
                | "claude-deepseek"
                | "matrix-pi-deepseek"
        ) {
            for cap in [limits, policy.with(&plugin(&name)).limits] {
                assert_eq!(
                    (cap.sessions_at_once, cap.turns_at_once),
                    (1000, 1000),
                    "{name}"
                );
                assert_eq!(
                    cap.starts_per_hour,
                    if name.starts_with("matrix-pi-") {
                        6
                    } else {
                        12
                    },
                    "{name}"
                );
            }
        } else if name == "claude-own" {
            let cap = (limits.sessions_at_once, limits.turns_at_once);
            assert_eq!((cap, limits.starts_per_hour), ((8, 8), 1000));
        } else {
            assert!(
                limits.sessions_at_once <= 2 && limits.turns_at_once <= 2,
                "{name}"
            );
        }
    }
}

#[test]
fn a_plugin_only_adds_to_what_the_host_says() {
    for (name, host) in hosts() {
        let extra = plugin(&name);
        assert_eq!(looser(&host, &extra), Vec::<&str>::new(), "{name}");
        let both = host.with(&extra);
        assert_eq!(both.check(), Ok(()), "{name}");
        for (signal, rules) in &host.signals {
            let kept = rules.iter().all(|it| both.signals[signal].contains(it));
            assert!(kept, "{name}: {signal}");
        }
    }
}

#[test]
fn a_looser_value_is_found_by_its_name() {
    let (_, host) = hosts().pop_first().unwrap();
    let strict = Extra {
        admission_needed: true,
        confirm_needed: true,
        unlisted_signal_holds: true,
        signals: host
            .signals
            .iter()
            .map(|(name, rules)| (name.clone(), rules[0].clone()))
            .collect(),
        ..Extra::default()
    };
    assert_eq!(looser(&host, &strict), Vec::<&str>::new());
    let mut limits = host.limits;
    limits.turns_at_once += 1;
    let mut alone = host.alone;
    alone.account.full += 1;
    let mut aside = host.aside;
    aside.gap_ms -= 1;
    let mut loose = Extra {
        start_gap_ms: Some(host.start_gap_ms - 1),
        brake_crashes: Some(host.brake_crashes + 1),
        limits: Some(limits),
        alone: Some(alone),
        aside: Some(aside),
        unlisted_signal_holds: false,
        places: Some(BTreeSet::new()),
        ..strict
    };
    loose.signals.pop_first();
    let expected = [
        "start_gap_ms",
        "brake_crashes",
        "limits.turns_at_once",
        "alone.account",
        "aside.gap_ms",
        "unlisted_signal_holds",
        "signals",
        "places",
    ];
    assert_eq!(looser(&host, &loose), expected);
}

#[test]
fn only_plugins_that_the_host_names_have_an_account() {
    let values: Values = read("host/account-values.json");
    let hosts: BTreeSet<String> = (hosts().keys()).map(|name| files(name).0.into()).collect();
    let has = |name: &String| {
        next()
            .join("plugins")
            .join(name)
            .join("account.json")
            .exists()
    };
    let plugins: BTreeSet<String> = names("plugins").into_iter().filter(has).collect();
    assert_eq!(hosts, plugins);
    assert!(!values.refused.is_empty());
    for name in values.refused {
        assert!(!hosts.contains(&name), "{name} is refused");
    }
}

/// Every value of an object by its path; the rules of a signal are one value.
fn paths(value: &Value, path: &str, found: &mut BTreeSet<String>) {
    match value.as_object() {
        Some(fields) => {
            for (name, value) in fields {
                let dot = if path.is_empty() { "" } else { "." };
                paths(value, &format!("{path}{dot}{name}"), found);
            }
        }
        _ => {
            found.insert(path.into());
        }
    }
}

#[test]
fn every_value_says_where_it_comes_from() {
    let values: Values = read("host/account-values.json");
    for name in hosts().keys() {
        let mut found = BTreeSet::new();
        paths(&read(&format!("host/accounts/{name}.json")), "", &mut found);
        let marks = &values.marks[name];
        assert_eq!(
            marks.keys().cloned().collect::<BTreeSet<_>>(),
            found,
            "{name}"
        );
        assert!(marks.values().any(|it| matches!(it, Mark::Old)), "{name}");
        assert!(marks.values().any(|it| matches!(it, Mark::Ours)), "{name}");
    }
    assert_eq!(values.marks.len(), hosts().len());
}

#[test]
fn a_refusal_that_nobody_knows_closes_the_account_until_a_person_looks() {
    for (name, mut policy) in hosts() {
        policy = policy.with(&plugin(&name));
        policy.places.insert(place());
        let mut limits = policy.limits;
        let one = limits.sessions_at_once == 1;
        let world = World::with(policy);
        world.worker("a", 1);
        world
            .accounts
            .signal(ACCOUNT, signal("never heard of"))
            .unwrap();
        world.time.pass(9 * 24 * HOUR);
        let hold = "unlisted_signal".into();
        let refusal = world.ask(&start("b", 2)).unwrap_err();
        assert_eq!(refusal.why, Reason::Held { hold }, "{name}");
        let hold = world.state().holds[0].id;
        assert!(world.accounts.release(ACCOUNT, hold, By::Program).is_err());
        world.accounts.release(ACCOUNT, hold, By::Person).unwrap();
        if one && world.state().holds.is_empty() {
            world.time.pass(MINUTE);
            let refusal = world.ask(&start("b", 2)).unwrap_err();
            assert_eq!(refusal.why, Reason::SessionsAtOnce, "{name}");
            continue;
        }
        world.worker("b", 2);
        world.time.pass(MINUTE);
        if limits.sessions_at_once > 2 {
            world.worker("c", 3);
            world.time.pass(MINUTE);
            limits.sessions_at_once = 2;
            world
                .accounts
                .configure(
                    ACCOUNT,
                    &[Extra {
                        limits: Some(limits),
                        ..Default::default()
                    }],
                )
                .unwrap();
        }
        let refusal = world.ask(&start("d", 4)).unwrap_err();
        assert_eq!(refusal.why, Reason::SessionsAtOnce, "{name}");
    }
}

#[test]
fn a_connection_failure_holds_the_whole_account_for_one_minute() {
    for name in ["codex", "antigravity"] {
        let host = hosts().remove(name).unwrap();
        let plugin = plugin(name);
        for mut policy in [host.clone(), host.with(&plugin)] {
            policy.places.insert(place());
            let world = World::with(policy);
            world.worker("a", 1);
            let mut failure = signal("serverOverloaded");
            failure.group = Some("one".into());
            world.accounts.signal(ACCOUNT, failure).unwrap();
            let holds = world.state().holds;
            assert_eq!(holds.len(), 1);
            assert_eq!(holds[0].group, None);
            world.time.pass(MINUTE - 1);
            assert_eq!(
                world.ask(&start("b", 2)).unwrap_err().why,
                Reason::Held {
                    hold: "overloaded".into()
                },
                "{name}"
            );
            world.time.pass(1);
            world.ask(&start("b", 2)).unwrap();
        }
    }
}

/// Nothing but a person acts for this account, and nothing but a person opens
/// it again after any refusal. Time alone never does.
#[test]
fn the_protected_account_has_no_automatic_use() {
    let host = hosts().remove("claude-code").unwrap();
    for mut policy in [host.clone(), host.with(&plugin("claude-code"))] {
        assert_eq!(policy.limits.sessions_at_once, 1);
        assert_eq!(policy.limits.turns_at_once, 1);
        assert_eq!(policy.alone.session.full, 0);
        assert_eq!(policy.alone.account.full, 0);
        assert_eq!(policy.alone.unasked_in_row, 0);
        assert_eq!(policy.alone.restarts, 0);
        assert_eq!(policy.aside.per_hour, 0);
        assert!(policy.admission_needed);
        policy.places.insert(place());
        let names: Vec<_> = policy.signals.keys().cloned().collect();
        for name in names.iter().map(String::as_str).chain(["unknown"]) {
            let world = World::with(policy.clone());
            world.accounts.signal(ACCOUNT, signal(name)).unwrap();
            world.time.pass(30 * 24 * HOUR);
            let hold = world.state().holds[0].clone();
            assert!(
                world
                    .accounts
                    .release(ACCOUNT, hold.id, By::Program)
                    .is_err(),
                "{name}"
            );
            assert!(world.ask(&start("a", 1)).is_err(), "{name}");
        }
        let world = World::with(policy);
        world.worker("a", 1);
        world.time.pass(2 * MINUTE);
        // The service refuses unasked starts. Unasked turns have no budget.
        let timer = common::by(By::Unasked, common::turn("a", 2, 1));
        assert!(world.ask(&timer).is_err());
        world.ask(&common::turn("a", 3, 1)).unwrap();
    }
}

#[test]
fn ordinary_starts_do_not_wait_seconds_or_stop_at_twelve_or_thirty() {
    use account_authority::{Reported, Sent};
    for provider in ["codex", "antigravity"] {
        let mut policy = hosts()[provider].with(&plugin(provider));
        policy.places.insert(place());
        let world = World::with(policy);
        for n in 1..=32 {
            world.time.pass(1);
            let a = start(&format!("s-{n}"), n);
            assert_eq!(world.send(&a), Ok(Sent::Written), "{provider} start {n}");
            world.tell(&a, Reported::Began);
            world.tell(&a, Reported::Ended);
        }
    }
}
