//! Requests of the agent that wait for a person: tool approvals and questions.
//!
//! The live request ids decide what waits, never a transcript row or the
//! read/unread state. This is presentation, not approval authority.

mod input;

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Never, Now, Outcome, Rules};
pub use input::describe;

pub const MAX_CACHED_INPUTS: usize = 8;
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    requests: BTreeMap<String, Request>,
    /// Bounded presentation copies that survive when the transcript rows leave
    /// memory. `requests`, not this cache, determines what waits.
    inputs: VecDeque<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    /// `None` when only the id is known, from a worker's snapshot.
    question: Option<bool>,
    child: bool,
    subagent_id: Option<String>,
    tool: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// The agent asked. The same id may be asked again with new details.
    Request {
        id: String,
        question: bool,
        child: bool,
        subagent_id: Option<String>,
        tool: Option<String>,
        /// `None` when the details exceed [`MAX_INPUT_BYTES`]: they are then
        /// read from the transcript and never cached in part.
        input: Option<Value>,
    },
    Resolve {
        id: String,
    },
    /// A tool call finished, so whatever it asked is settled.
    ToolFinished {
        tool: String,
        child: bool,
        subagent_id: Option<String>,
    },
    /// The turn ended; a subagent may still wait beyond it.
    TurnEnded,
    /// The worker is gone, or the conversation was cleared.
    AllGone,
    /// The worker reported exactly which requests are live.
    Reconcile {
        ids: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The pending inputs changed, even if the counts did not.
    InputsChanged,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub approvals: usize,
    pub questions: usize,
    /// Live requests whose kind is no longer known.
    pub other: usize,
}

fn is_child(tool_call: &Value) -> bool {
    tool_call
        .pointer("/_cowboy/subagent")
        .is_some_and(Value::is_object)
}

fn subagent_id(tool_call: &Value) -> Option<String> {
    tool_call
        .pointer("/_cowboy/subagent/sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

impl Command {
    /// A permission request as the agent sent it.
    #[must_use]
    pub fn request(id: &str, tool_call: &Value, options: &Value) -> Self {
        let raw = &tool_call["rawInput"];
        let question = tool_call.pointer("/_cowboy/elicitation").is_some()
            || (raw["question"].is_string() && raw["options"].is_array());
        // Never cut an option id or a form schema: cache the input whole or
        // not at all.
        let input = Some(describe(tool_call, options, question)).filter(|input| {
            serde_json::to_vec(input)
                .is_ok_and(|bytes| bytes.len().saturating_add(id.len()) <= MAX_INPUT_BYTES)
        });
        Self::Request {
            id: id.to_owned(),
            question,
            child: is_child(tool_call),
            subagent_id: subagent_id(tool_call),
            tool: tool_call["toolCallId"].as_str().map(str::to_owned),
            input,
        }
    }

    /// A session update, when it finishes a tool call.
    #[must_use]
    pub fn from_update(update: &Value) -> Option<Self> {
        if update["sessionUpdate"] != "tool_call_update"
            || !matches!(update["status"].as_str(), Some("completed" | "failed"))
        {
            return None;
        }
        Some(Self::ToolFinished {
            tool: update["toolCallId"].as_str()?.to_owned(),
            child: is_child(update),
            subagent_id: subagent_id(update),
        })
    }
}

impl Request {
    /// Tool call ids are local to one agent, so a completion settles only
    /// requests of the agent that reported it.
    fn asked_by(&self, tool: &str, child: bool, subagent_id: Option<&str>) -> bool {
        self.tool.as_deref() == Some(tool)
            && self.child == child
            && (!child
                || self
                    .subagent_id
                    .as_deref()
                    .is_some_and(|own| Some(own) == subagent_id))
    }
}

impl State {
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.requests.contains_key(id)
    }

    /// Live request ids in id order, each with whether it is a question.
    pub fn requests(&self) -> impl Iterator<Item = (&str, bool)> {
        self.requests
            .iter()
            .map(|(id, request)| (id.as_str(), request.question == Some(true)))
    }

    /// The cached details, oldest first.
    pub fn inputs(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.inputs.iter().map(|(id, input)| (id.as_str(), input))
    }

    #[must_use]
    pub fn input(&self, id: &str) -> Option<&Value> {
        self.inputs
            .iter()
            .find(|(cached, _)| cached == id)
            .map(|(_, input)| input)
    }

    #[must_use]
    pub fn summary(&self) -> Summary {
        let mut summary = Summary::default();
        for request in self.requests.values() {
            match request.question {
                Some(true) => summary.questions += 1,
                Some(false) => summary.approvals += 1,
                None => summary.other += 1,
            }
        }
        summary
    }

    fn cache(&mut self, id: String, input: Option<Value>) {
        // A reused request id must not inherit the old prompt's details.
        self.inputs.retain(|(cached, _)| *cached != id);
        if let Some(input) = input {
            if self.inputs.len() == MAX_CACHED_INPUTS {
                self.inputs.pop_front();
            }
            self.inputs.push_back((id, input));
        }
    }
}

pub struct Attention;

impl Rules for Attention {
    const FAMILY: &'static str = "attention";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Never> {
        let mut next = state.clone();
        let mut changed = false;
        match command {
            Command::Request {
                id,
                question,
                child,
                subagent_id,
                tool,
                input,
            } => {
                changed = true;
                next.requests.insert(
                    id.clone(),
                    Request {
                        question: Some(question),
                        child,
                        subagent_id,
                        tool,
                    },
                );
                next.cache(id, input);
            }
            Command::Resolve { id } => {
                next.requests.remove(&id);
            }
            Command::ToolFinished {
                tool,
                child,
                subagent_id,
            } => next
                .requests
                .retain(|_, request| !request.asked_by(&tool, child, subagent_id.as_deref())),
            Command::TurnEnded => next.requests.retain(|_, request| request.child),
            Command::AllGone => next.requests.clear(),
            Command::Reconcile { ids } => {
                next.requests.retain(|id, _| ids.contains(id));
                changed = next.requests.len() != state.requests.len();
                for id in ids {
                    next.requests.entry(id).or_insert_with(|| {
                        changed = true;
                        Request {
                            question: None,
                            child: true,
                            subagent_id: None,
                            tool: None,
                        }
                    });
                }
            }
        }
        changed |= next.requests.len() != state.requests.len();
        let live = &next.requests;
        next.inputs.retain(|(id, _)| live.contains_key(id));
        let outcome = Outcome::new(next);
        Ok(if changed {
            outcome.event(Event::InputsChanged)
        } else {
            outcome
        })
    }
}
