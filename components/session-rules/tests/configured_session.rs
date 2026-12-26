//! Title and options of a session, as one of its commands.
#![allow(clippy::unwrap_used)]

use matrix_session_rules::configuration::{self, Selection};
use matrix_session_rules::session::{
    Command, Context, Correction, Effect, Event, Facts, Identity, Input, Kind, New, Origin,
    Refusal, Session, State, Text, corrections,
};
use matrix_session_rules::{Now, Outcome, Rules, Status};
use serde_json::{Map, Value, json};

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn decide(state: &State, command: Command) -> Decided {
    let facts = Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
}

fn choose(id: &str, value: Value) -> Selection {
    Selection {
        id: id.into(),
        value,
        reserved: false,
        billable: false,
        by_owner: false,
    }
}

fn configure(selection: Selection, needs_idle: bool) -> Command {
    Command::Configure {
        selection,
        marks: Map::new(),
        needs_idle,
    }
}

fn rename(title: &str, only: Option<&str>) -> Command {
    Command::Rename {
        title: title.into(),
        only: only.map(str::to_owned),
    }
}

fn new() -> State {
    State::new(Identity::default(), Status::Running)
}

fn after(state: &State, command: Command) -> State {
    let out = decide(state, command).unwrap();
    assert!(out.effects.is_empty() && out.events.is_empty());
    out.state
}

#[test]
fn a_title_that_matrix_makes_does_not_replace_a_chosen_one() {
    let state = after(&new(), rename("provider · /x", None));
    let auto = after(&state, rename("first words", Some("provider · /x")));
    assert_eq!(auto.settings.title.as_deref(), Some("first words"));
    let chosen = after(&state, rename("mine", None));
    let kept = after(&chosen, rename("first words", Some("provider · /x")));
    assert_eq!(kept.settings.title.as_deref(), Some("mine"));
}

#[test]
fn a_choice_is_kept_until_the_agent_no_longer_offers_it() {
    let state = after(&new(), configure(choose("model", json!("a")), false));
    let state = after(&state, configure(choose("fast", json!(true)), false));
    let before = state.settings.preferences.clone().unwrap();
    assert_eq!(before, json!({"model": "a", "fast": true}));
    let found = corrections(&before, &json!({"model": "b"}));
    let correction = |option: &str, from: Value, to: Option<Value>| Correction {
        option: option.into(),
        from,
        to,
    };
    let model = correction("model", json!("a"), Some(json!("b")));
    let fast = correction("fast", json!(true), None);
    assert_eq!(found, [fast, model]);
    let corrected = Command::Corrected { corrections: found };
    let now = after(&state, corrected.clone());
    assert_eq!(now.settings.preferences, Some(json!({"model": "b"})));
    // A choice that came after the report stays.
    let again = after(&state, configure(choose("model", json!("c")), false));
    let now = after(&again, corrected);
    assert_eq!(now.settings.preferences, Some(json!({"model": "c"})));
}

#[test]
fn a_bad_choice_changes_nothing() {
    let refused = |selection, why| {
        let said = decide(&new(), configure(selection, false)).err();
        assert_eq!(said, Some(Refusal::Setting(why)));
    };
    refused(choose("", json!("x")), configuration::Refusal::InvalidId);
    refused(choose("a", json!([])), configuration::Refusal::InvalidValue);
    let paid = Selection {
        billable: true,
        ..choose("paid", json!(true))
    };
    refused(paid, configuration::Refusal::NeedsOwner);
    let long = "x".repeat(20_000);
    let said = decide(&new(), configure(choose("a", json!(long)), false));
    assert_eq!(said, Err(Refusal::TooLong));
    assert_eq!(decide(&new(), rename(&long, None)), Err(Refusal::TooLong));
    // One that is too long already can still get shorter.
    let mut state = new();
    state.settings.title = Some("x".repeat(30_000));
    assert!(decide(&state, rename(&long, None)).is_ok());
}

#[test]
fn what_starts_the_worker_again_waits_for_the_turn() {
    let change = || configure(choose("budget", json!("large")), true);
    let submit = Command::Submit {
        new: New {
            id: "p".into(),
            cmid: Some("p".into()),
            kind: Kind::Prompt,
            text: Text::Given,
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    };
    let sent = decide(&new(), submit).unwrap().state;
    assert_eq!(decide(&sent, change()), Err(Refusal::NotIdle));
    for status in [Status::Busy, Status::Starting] {
        let works = State::new(Identity::default(), status);
        assert_eq!(decide(&works, change()), Err(Refusal::NotIdle));
    }
    // Any other choice goes to the worker as it is.
    let other = decide(&sent, configure(choose("model", json!("a")), false));
    assert!(other.is_ok());
    after(&new(), change());
}
