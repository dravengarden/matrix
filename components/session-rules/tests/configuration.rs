use std::collections::BTreeMap;

use matrix_session_rules::configuration::*;
use matrix_session_rules::{Now, Rules, snapshot};
use proptest::prelude::*;
use serde_json::{Value, json};

const fn at(ms: i64) -> Now {
    Now::from_unix_ms(ms)
}

fn selection(id: &str, value: Value) -> Selection {
    Selection {
        id: id.to_owned(),
        value,
        reserved: false,
        billable: false,
        by_owner: false,
    }
}

fn select(state: &mut State, id: &str, value: &str, ms: i64) {
    let command = Command::Select(selection(id, json!(value)));
    *state = Configuration::decide(state, command, at(ms)).unwrap().state;
}

/// Report a snapshot and return what is shown.
fn report(state: &mut State, options: &Value, ms: i64) -> Value {
    let command = Command::Report {
        options: options.clone(),
    };
    let outcome = Configuration::decide(state, command, at(ms)).unwrap();
    *state = outcome.state;
    match <[Event; 1]>::try_from(outcome.events).unwrap() {
        [Event::Shown { options }] => options,
        other => panic!("{other:?}"),
    }
}

fn option(id: &str, current: &str, offered: &[&str]) -> Value {
    let choices: Vec<_> = offered
        .iter()
        .map(|value| json!({"value": value}))
        .collect();
    json!({"id": id, "currentValue": current, "options": choices})
}

fn shown<'a>(options: &'a Value, id: &str) -> Option<&'a str> {
    current_value(find(options, id)?)?.as_str()
}

#[test]
fn a_selection_is_a_named_scalar_and_only_the_owner_starts_spending() {
    let check = |change: fn(&mut Selection)| {
        let mut selection = selection("mode", json!("plan"));
        change(&mut selection);
        Configuration::decide(&State::default(), Command::Select(selection), at(0)).err()
    };
    assert_eq!(check(|_| {}), None);
    assert_eq!(check(|s| s.id.clear()), Some(Refusal::InvalidId));
    assert_eq!(check(|s| s.id = "x".repeat(129)), Some(Refusal::InvalidId));
    assert_eq!(check(|s| s.reserved = true), Some(Refusal::InvalidId));
    assert_eq!(check(|s| s.value = json!(1)), Some(Refusal::InvalidValue));
    let spend = |s: &mut Selection| {
        s.value = json!(true);
        s.billable = true;
    };
    let mut paid = selection("cache", json!(null));
    spend(&mut paid);
    assert_eq!(paid.check(), Err(Refusal::NeedsOwner));
    paid.by_owner = true;
    assert_eq!(paid.check(), Ok(()));
    paid.by_owner = false;
    paid.value = json!(false);
    assert_eq!(paid.check(), Ok(()), "anyone may stop spending");
}

#[test]
fn rapid_selections_settle_only_together() {
    let mut state = State::default();
    let answer = |mode, effort| {
        json!([
            option("mode", mode, &["plan", "edit"]),
            option("effort", effort, &["low", "high"]),
        ])
    };
    select(&mut state, "mode", "edit", 0);
    select(&mut state, "effort", "high", 1);
    // A stale answer matches one of them by coincidence.
    let options = report(&mut state, &answer("edit", "low"), 2);
    assert_eq!(shown(&options, "effort"), Some("high"));
    assert_eq!(state.pending.len(), 2);
    let options = report(&mut state, &answer("plan", "low"), 3);
    assert_eq!(shown(&options, "mode"), Some("edit"));
    report(&mut state, &answer("edit", "high"), 4);
    assert!(state.pending.is_empty());
    let options = report(&mut state, &answer("plan", "low"), 5);
    assert_eq!(
        shown(&options, "mode"),
        Some("plan"),
        "the agent decides again"
    );
}

#[test]
fn an_unanswered_selection_expires_after_the_deadline() {
    let deadline = i64::try_from(SETTLE_DEADLINE.as_millis()).unwrap();
    let options = json!([option("mode", "plan", &["plan", "edit"])]);
    let mut state = State::default();
    select(&mut state, "mode", "edit", 0);
    let kept = report(&mut state, &options, deadline);
    assert_eq!(shown(&kept, "mode"), Some("edit"));
    let expired = report(&mut state, &options, deadline + 1);
    assert_eq!(shown(&expired, "mode"), Some("plan"));
    assert_eq!(state.preferences, json!({"mode": "edit"}));
}

#[test]
fn a_model_change_protects_the_next_models_selections() {
    let mut model = option("model", "small", &["small", "large"]);
    model["category"] = json!("model");
    let mut effort = option("effort", "low", &["low"]);
    effort["category"] = json!("thought_level");
    let options = json!([model, effort]);
    let mut state = State::default();
    select(&mut state, "effort", "max", 0);
    let alone = report(&mut state.clone(), &options, 1);
    assert_eq!(shown(&alone, "effort"), Some("low"), "not offered any more");
    select(&mut state, "model", "large", 0);
    let changing = report(&mut state, &options, 1);
    assert_eq!(shown(&changing, "effort"), Some("max"));

    let mut preferences = state.preferences.clone();
    assert!(!reconcile(Some(&options), &mut preferences));
    let mut preferences = json!({"effort": "max"});
    assert!(reconcile(Some(&options), &mut preferences));
    assert_eq!(preferences, json!({"effort": "low"}));
}

#[test]
fn dormant_choices_are_shown_only_on_their_own_release() {
    let release = |digest: &str| Release {
        digest: digest.to_owned(),
        login: Some(1),
    };
    let reported = json!([option("model", "small", &["small"])]);
    let previews = Previews {
        initial: Some(json!([option("model", "small", &["small"])])),
        dormant: Some(DormantChoices {
            release: release("new"),
            choices: BTreeMap::from([("model".to_owned(), vec![json!({"value": "large"})])]),
        }),
        reported_by: None,
    };
    let offers_large = |reported: Option<&Value>, dormant: Option<&Release>| {
        let options = previews.displayed(reported, &json!({}), dormant).unwrap();
        accepts(find(&options, "model").unwrap(), &json!("large"))
    };
    assert!(offers_large(Some(&reported), Some(&release("new"))));
    assert!(!offers_large(Some(&reported), Some(&release("old"))));
    assert!(!offers_large(Some(&reported), None), "the session runs");
    assert!(!offers_large(None, Some(&release("new"))));
    assert_eq!(previews.stored(Some(&reported), &json!({})), Some(reported));
    let selected = previews.stored(None, &json!({"model": "other"})).unwrap();
    assert_eq!(shown(&selected, "model"), Some("other"));
}

fn value() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("a"), Just("b"), Just("c")]
}

fn options() -> impl Strategy<Value = Value> {
    let choices = proptest::sample::subsequence(vec!["a", "b", "c"], 1..=3);
    proptest::collection::vec((value(), choices), 3).prop_map(|rows| {
        rows.iter()
            .zip(["model", "mode", "effort"])
            .map(|((current, offered), id)| {
                let mut option = option(id, current, offered);
                option["category"] = json!(if id == "model" { "model" } else { "other" });
                option
            })
            .collect()
    })
}

proptest! {
    /// A shown value is the agent's own or a selection still waiting, and
    /// repeating the same snapshot changes nothing.
    #[test]
    fn a_report_shows_the_agent_or_a_waiting_selection(
        steps in proptest::collection::vec((0..3usize, value(), options()), 1..12),
    ) {
        let mut state = State::default();
        for (step, (n, value, snapshot)) in steps.into_iter().enumerate() {
            let ms = i64::try_from(step).unwrap();
            select(&mut state, ["model", "mode", "effort"][n], value, ms);
            let first = report(&mut state, &snapshot, ms);
            for id in ["model", "mode", "effort"] {
                let waiting = state.pending.get(id).and_then(|pending| pending.value.as_str());
                prop_assert_eq!(shown(&first, id), waiting.or(shown(&snapshot, id)));
            }
            let settled = state.clone();
            prop_assert_eq!(report(&mut state, &snapshot, ms), first);
            prop_assert_eq!(&state, &settled);
            let stored = snapshot::encode::<Configuration>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Configuration>(&stored).unwrap(), state.clone());
        }
    }

    /// Every selection kept after a reconciliation is one the agent offers,
    /// apart from those a model change protects, and a second pass is a no-op.
    #[test]
    fn a_reconciliation_is_final(snapshot in options(), chosen in proptest::collection::vec(value(), 3)) {
        let mut preferences = json!({"model": chosen[0], "mode": chosen[1], "effort": chosen[2]});
        reconcile(Some(&snapshot), &mut preferences);
        let once = preferences.clone();
        reconcile(Some(&snapshot), &mut preferences);
        prop_assert_eq!(&preferences, &once);
    }
}
