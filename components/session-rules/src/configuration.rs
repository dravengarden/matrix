//! What a session's configuration options show and which values it keeps: the
//! selections people made, the agent's own snapshot, and the selections the
//! agent has not answered yet.
//!
//! Options and values keep the agent's JSON. The caller projects a Provider's
//! own controls into a snapshot before the rules see it.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Never, Now, Outcome, Rules};

/// A selection the agent never answers stops being shown after this long.
pub const SETTLE_DEADLINE: Duration = Duration::from_secs(30);
const MAX_ID_BYTES: usize = 128;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The durable selections, an object of scalar values by option id.
    pub preferences: Value,
    /// Selections the agent has not confirmed.
    pub pending: BTreeMap<String, Pending>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub value: Value,
    pub selected_at: Now,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub id: String,
    pub value: Value,
    /// The id is bookkeeping of the Controller, not an option.
    pub reserved: bool,
    /// The option can spend money, so switching it on is the owner's act.
    pub billable: bool,
    pub by_owner: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Select(Selection),
    /// Correct the selections by a snapshot of what the agent offers.
    Reconcile {
        options: Value,
    },
    /// Show a snapshot, with the unconfirmed selections kept in it.
    Report {
        options: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Selected,
    PreferencesCorrected,
    Shown { options: Value },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    InvalidId,
    InvalidValue,
    NeedsOwner,
}

impl Refusal {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::InvalidId => "configuration id is invalid",
            Self::InvalidValue => "configuration values must be a string id or boolean",
            Self::NeedsOwner => {
                "enabling paid cache protection requires interactive owner authorization"
            }
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

const fn is_scalar(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Bool(_))
}

impl Selection {
    pub fn check(&self) -> Result<(), Refusal> {
        if self.id.is_empty() || self.id.len() > MAX_ID_BYTES || self.reserved {
            return Err(Refusal::InvalidId);
        }
        if !is_scalar(&self.value) {
            return Err(Refusal::InvalidValue);
        }
        if self.billable && self.value == Value::Bool(true) && !self.by_owner {
            return Err(Refusal::NeedsOwner);
        }
        Ok(())
    }
}

pub struct Configuration;

impl Rules for Configuration {
    const FAMILY: &'static str = "configuration";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Refusal;

    fn decide(
        state: &State,
        command: Command,
        now: Now,
    ) -> Result<Outcome<State, Event, Never>, Refusal> {
        let mut next = state.clone();
        let event = match command {
            Command::Select(selection) => {
                selection.check()?;
                let Selection { id, value, .. } = selection;
                next.pending.insert(
                    id.clone(),
                    Pending {
                        value: value.clone(),
                        selected_at: now,
                    },
                );
                if !next.preferences.is_object() {
                    next.preferences = Value::Object(serde_json::Map::new());
                }
                next.preferences[id] = value;
                Event::Selected
            }
            Command::Reconcile { options } => {
                if !reconcile(Some(&options), &mut next.preferences) {
                    return Ok(Outcome::new(next));
                }
                Event::PreferencesCorrected
            }
            Command::Report { mut options } => {
                settle(&mut next.pending, &options, now);
                for (id, pending) in &next.pending {
                    set_current_value(&mut options, id, &pending.value);
                }
                Event::Shown { options }
            }
        };
        Ok(Outcome::new(next).event(event))
    }
}

/// Drop the selections a snapshot settles. They settle together, only when one
/// snapshot reports every one of them: during rapid preset taps a stale answer
/// can match one latest value by coincidence while the rest are still queued,
/// and settling that one alone let the next stale answer flip it back. A value
/// the agent no longer offers is dropped (unless a model change is pending,
/// whose old-model snapshots cannot judge the new model's options), and
/// everything expires so a lost command cannot pin a value the agent never
/// applied.
fn settle(pending: &mut BTreeMap<String, Pending>, options: &Value, now: Now) {
    let model_pending = pending.iter().any(|(id, selected)| {
        find(options, id).is_some_and(|option| {
            category(option) == Some("model") && accepts(option, &selected.value)
        })
    });
    pending.retain(|id, selected| {
        find(options, id).is_some_and(|option| {
            now.since(selected.selected_at) <= SETTLE_DEADLINE
                && (model_pending || accepts(option, &selected.value))
        })
    });
    let settled = pending.iter().all(|(id, selected)| {
        find(options, id).is_some_and(|option| current_value(option) == Some(&selected.value))
    });
    if settled {
        pending.clear();
    }
}

fn id(option: &Value) -> Option<&str> {
    option.get("id").and_then(Value::as_str)
}

fn category(option: &Value) -> Option<&str> {
    option.get("category").and_then(Value::as_str)
}

/// The option with this id in a snapshot.
#[must_use]
pub fn find<'a>(options: &'a Value, wanted: &str) -> Option<&'a Value> {
    options
        .as_array()?
        .iter()
        .find(|option| id(option) == Some(wanted))
}

#[must_use]
pub fn current_value(option: &Value) -> Option<&Value> {
    option
        .get("currentValue")
        .or_else(|| option.get("current_value"))
}

/// Set one option's current value in a snapshot; whether the option exists.
pub fn set_current_value(options: &mut Value, wanted: &str, value: &Value) -> bool {
    let Some(option) = options
        .as_array_mut()
        .and_then(|options| options.iter_mut().find(|option| id(option) == Some(wanted)))
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let key = if option.contains_key("current_value") && !option.contains_key("currentValue") {
        "current_value"
    } else {
        "currentValue"
    };
    option.insert(key.to_owned(), value.clone());
    true
}

/// Whether an option offers a value. One without a choice list takes any.
#[must_use]
pub fn accepts(option: &Value, value: &Value) -> bool {
    option
        .get("options")
        .is_none_or(|choices| offers(choices, value))
}

fn offers(choices: &Value, value: &Value) -> bool {
    match choices {
        Value::Array(choices) => choices.iter().any(|choice| offers(choice, value)),
        Value::Object(choice) => {
            choice.get("value") == Some(value)
                || choice
                    .get("options")
                    .is_some_and(|nested| offers(nested, value))
        }
        _ => choices == value,
    }
}

/// Reconcile durable selections with the provider's authoritative option
/// snapshot. A selected value may legitimately differ from `currentValue`
/// while the provider is applying it, but a value that disappeared from the
/// advertised choices must never be replayed into a recreated worker.
pub fn reconcile(options: Option<&Value>, preferences: &mut Value) -> bool {
    let Some(options) = options.and_then(Value::as_array) else {
        return false;
    };
    let Some(preferences) = preferences.as_object_mut() else {
        return false;
    };
    let changing_model = options.iter().any(|option| {
        category(option) == Some("model")
            && id(option).is_some_and(|id| {
                preferences.get(id).is_some_and(|selected| {
                    current_value(option) != Some(selected) && accepts(option, selected)
                })
            })
    });
    let mut changed = false;
    for option in options {
        // A queued model change can still receive snapshots for the prior
        // model. Its reasoning limits cannot retire the next model's preset.
        if changing_model && category(option) == Some("thought_level") {
            continue;
        }
        let Some(id) = id(option) else {
            continue;
        };
        let Some(selected) = preferences.get(id) else {
            continue;
        };
        if accepts(option, selected) {
            continue;
        }
        match current_value(option).filter(|value| is_scalar(value)) {
            Some(replacement) if replacement == selected => {}
            Some(replacement) => {
                preferences.insert(id.to_owned(), replacement.clone());
                changed = true;
            }
            None => {
                preferences.remove(id);
                changed = true;
            }
        }
    }
    changed
}

/// Append each addition `{value, name}` to the flat choice list of the option
/// with the same id when no choice has its value. Grouped choice lists are left
/// alone: an ungrouped entry would change how the agent's groups render.
pub fn add_choices(snapshot: &mut Value, additions: &BTreeMap<String, Vec<Value>>) -> bool {
    let Some(options) = snapshot.as_array_mut() else {
        return false;
    };
    let mut changed = false;
    for option in options {
        let Some(additions) = id(option).and_then(|id| additions.get(id)) else {
            continue;
        };
        let Some(choices) = option.get_mut("options").and_then(Value::as_array_mut) else {
            continue;
        };
        if choices
            .iter()
            .any(|choice| choice.get("options").is_some() || choice.get("value").is_none())
        {
            continue;
        }
        for addition in additions {
            let Some(value) = addition.get("value") else {
                continue;
            };
            if !choices
                .iter()
                .any(|choice| choice.get("value") == Some(value))
            {
                choices.push(addition.clone());
                changed = true;
            }
        }
    }
    changed
}

/// The Provider generation and login a snapshot or a preview belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub digest: String,
    pub login: Option<u64>,
}

/// Option previews shown before, or instead of, a current agent snapshot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Previews {
    /// Signed defaults and presets before the first agent snapshot.
    pub initial: Option<Value>,
    /// Choices of an exited session's pinned generation that its snapshot,
    /// reported by an earlier generation, lacks.
    pub dormant: Option<DormantChoices>,
    /// Who reported the current snapshot, when this Controller saw it.
    pub reported_by: Option<Release>,
}

/// Display-only choices of an exited session's pinned generation. They apply
/// only while the session stays exited on the release they were gathered for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DormantChoices {
    pub release: Release,
    pub choices: BTreeMap<String, Vec<Value>>,
}

impl Previews {
    /// What the Controller treats as the session's options: the agent's last
    /// snapshot, else the signed preview. Never includes dormant choices.
    #[must_use]
    pub fn stored(&self, reported: Option<&Value>, preferences: &Value) -> Option<Value> {
        if let Some(options) = reported {
            return Some(options.clone());
        }
        let mut options = self.initial.clone()?;
        for (id, value) in preferences.as_object().into_iter().flatten() {
            set_current_value(&mut options, id, value);
        }
        Some(options)
    }

    /// What a person sees. `dormant` names the pinned release of a session
    /// that has exited and is not about to run.
    #[must_use]
    pub fn displayed(
        &self,
        reported: Option<&Value>,
        preferences: &Value,
        dormant: Option<&Release>,
    ) -> Option<Value> {
        let mut options = self.stored(reported, preferences)?;
        if reported.is_some()
            && let Some(preview) = &self.dormant
            && dormant == Some(&preview.release)
        {
            add_choices(&mut options, &preview.choices);
        }
        Some(options)
    }
}
