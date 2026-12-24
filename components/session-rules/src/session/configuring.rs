//! The title of a session and the options that people chose for its agent.
//! [`configuration`] has the rules for one choice.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::super::{
    Rules as _, Status,
    configuration::{self, Configuration, Selection},
};
use super::{Command, Refusal, Turn};

type Done = Result<(), Refusal>;

/// Title and choices together. The rest of the state needs the space.
const MAX_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// None: whoever has the session's other data knows it.
    pub title: Option<String>,
    /// The choices, by option. None as above.
    pub preferences: Option<Value>,
}

/// The agent does not offer a choice any more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    pub option: String,
    pub from: Value,
    pub to: Option<Value>,
}

impl Settings {
    fn bytes(&self) -> usize {
        let title = self.title.as_ref().map_or(0, String::len);
        title + (self.preferences.as_ref()).map_or(0, |all| all.to_string().len())
    }
}

/// The differences between the choices before and after a report of the agent.
#[must_use]
pub fn corrections(before: &Value, after: &Value) -> Vec<Correction> {
    let changed = |(option, from): (&String, &Value)| {
        let to = after.get(option).cloned();
        (to.as_ref() != Some(from)).then(|| Correction {
            option: option.clone(),
            from: from.clone(),
            to,
        })
    };
    let before = before.as_object().into_iter().flatten();
    before.filter_map(changed).collect()
}

impl Turn<'_> {
    pub(super) fn sets(&mut self, command: Command) -> Done {
        let before = self.s.settings.clone();
        match command {
            Command::Rename { title, only } => {
                if only.is_none_or(|only| Some(&only) == before.title.as_ref()) {
                    self.s.settings.title = Some(title);
                }
            }
            Command::Configure {
                selection,
                marks,
                needs_idle,
            } => self.configure(selection, marks, needs_idle)?,
            Command::Corrected { corrections } => {
                let all = self.s.settings.preferences.as_mut();
                let all = all.and_then(Value::as_object_mut);
                if let Some(all) = all {
                    for Correction { option, from, to } in corrections {
                        // Somebody may have chosen again meanwhile.
                        if all.get(&option) == Some(&from) {
                            match to {
                                Some(to) => drop(all.insert(option, to)),
                                None => drop(all.remove(&option)),
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        let (was, now) = (before.bytes(), self.s.settings.bytes());
        if now > MAX_BYTES && now > was {
            return Err(Refusal::TooLong);
        }
        Ok(())
    }

    fn configure(
        &mut self,
        selection: Selection,
        marks: Map<String, Value>,
        needs_idle: bool,
    ) -> Done {
        let works = matches!(self.s.status, Status::Busy | Status::Starting);
        if needs_idle && (works || !self.s.gate(false).free) {
            return Err(Refusal::NotIdle);
        }
        let chosen = self.s.settings.preferences.take();
        let state = configuration::State {
            preferences: chosen.unwrap_or_else(|| Value::Object(Map::new())),
            pending: std::collections::BTreeMap::new(),
        };
        let select = configuration::Command::Select(selection);
        let out = Configuration::decide(&state, select, self.now).map_err(Refusal::Setting)?;
        let mut chosen = out.state.preferences;
        if let Some(chosen) = chosen.as_object_mut() {
            chosen.extend(marks);
        }
        self.s.settings.preferences = Some(chosen);
        Ok(())
    }
}
