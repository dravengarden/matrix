//! Interpret worker bodies identically at receipt, replay and display.
use anyhow::{Result, bail, ensure};
use machine_wire::{Frame, MachineFrame, RuntimeEvent as Wire, WorkerState};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Choice {
    pub option_id: String,
    pub kind: Option<String>,
}

#[derive(Deserialize)]
struct Tool {
    title: String,
}

pub(super) struct Question {
    pub request_id: String,
    pub title: String,
    pub options: Vec<Choice>,
    pub form: Option<super::form::Form>,
}

#[derive(Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
enum Update {
    AgentMessageChunk {
        #[serde(default, rename = "messageId")]
        message_id: Option<serde_json::Value>,
        content: Content,
    },
    #[serde(other)]
    Other,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Content {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}

/// How one report moves the answer of a turn along.
pub(super) enum Said {
    Text(String, Option<serde_json::Value>),
    /// A tool, a plan. What the agent says next is another message.
    Work,
    /// Notes beside the answer, which may continue after them.
    Aside,
}

pub(super) enum Body {
    Started { command_id: String, turn_id: String },
    Ended(String),
    Rejected(String),
    Ready,
    Crash,
    Exit(WorkerState),
    Ask(Question),
    Resolved(String),
    Text(String, Option<serde_json::Value>),
    Observation,
}

impl Body {
    pub fn decode(raw: &str) -> Result<Self> {
        let MachineFrame::Runtime {
            frame: Frame::WorkerEvent { event, .. },
        } = machine_wire::decode_from(machine_wire::FromPeer::Machine, raw)
            .map_err(|_| anyhow::anyhow!("invalid worker report"))?
        else {
            bail!("expected worker event")
        };
        Self::from_wire(&event)
    }

    pub fn from_wire(event: &Wire) -> Result<Self> {
        Ok(match event {
            Wire::TurnStarted {
                command_id,
                turn_id,
            } => Self::Started {
                command_id: command_id.clone(),
                turn_id: turn_id.clone(),
            },
            Wire::TurnEnded { turn_id, .. } => Self::Ended(turn_id.clone()),
            Wire::CommandRejected { command_id, .. }
            | Wire::UndeliveredPrompt { command_id, .. } => Self::Rejected(command_id.clone()),
            Wire::Ready { .. }
            | Wire::Status {
                state: WorkerState::Running,
                ..
            } => Self::Ready,
            Wire::Status {
                state: WorkerState::Crashed,
                ..
            } => Self::Crash,
            Wire::Status {
                state: state @ WorkerState::Exited,
                ..
            } => Self::Exit(state.clone()),
            Wire::PermissionRequest {
                request_id,
                tool_call,
                options,
            } => {
                let Tool { title } = serde_json::from_value(tool_call.clone())?;
                let options: Vec<Choice> = serde_json::from_value(options.clone())?;
                let mut ids = std::collections::HashSet::new();
                ensure!(
                    !request_id.trim().is_empty()
                        && !title.trim().is_empty()
                        && !options.is_empty()
                        && options
                            .iter()
                            .all(|o| !o.option_id.trim().is_empty() && ids.insert(&o.option_id)),
                    "invalid question"
                );
                Self::Ask(Question {
                    request_id: machine_link::question_key(request_id),
                    title,
                    options,
                    form: super::form::Form::of(tool_call),
                })
            }
            Wire::PermissionResolved { request_id, .. } => {
                Self::Resolved(machine_link::question_key(request_id))
            }
            Wire::Update { update, .. } => match serde_json::from_value(update.clone())? {
                Update::AgentMessageChunk {
                    content: Content::Text { text },
                    message_id,
                } => Self::Text(text, message_id),
                _ => Self::Observation,
            },
            Wire::Malformed | Wire::Unrecognized => bail!("invalid worker event"),
            Wire::Status { .. }
            | Wire::AgentSessionId { .. }
            | Wire::Error { .. }
            | Wire::ConfigOptions { .. }
            | Wire::ContextUsage { .. }
            | Wire::ScheduleWakeup { .. }
            | Wire::Unknown { .. } => Self::Observation,
        })
    }

    /// The same boundaries between messages as the previous Matrix kept.
    pub fn said(raw: &str) -> Result<Said> {
        let MachineFrame::Runtime {
            frame: Frame::WorkerEvent { event, .. },
        } = machine_wire::decode_from(machine_wire::FromPeer::Machine, raw)
            .map_err(|_| anyhow::anyhow!("invalid worker report"))?
        else {
            bail!("expected worker event")
        };
        if let Self::Text(text, id) = Self::from_wire(&event)? {
            return Ok(Said::Text(text, id));
        }
        let Wire::Update { update, .. } = &event else {
            return Ok(Said::Aside);
        };
        Ok(match update["sessionUpdate"].as_str() {
            None
            | Some(
                "agent_message_chunk"
                | "user_message_chunk"
                | "agent_thought_chunk"
                | "usage_update"
                | "available_commands_update"
                | "current_mode_update"
                | "config_option_update"
                | "notice",
            ) => Said::Aside,
            Some(_) => Said::Work,
        })
    }

    pub fn command(&self) -> Option<&str> {
        match self {
            Self::Started { command_id, .. }
            | Self::Ended(command_id)
            | Self::Rejected(command_id) => Some(command_id),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_worker_events() {
        let mut questions = Vec::new();
        let mut resolved = Vec::new();
        let mut saw_text = false;
        for raw in include_str!("../../../machine-wire/tests/data/worker-events.jsonl").lines() {
            match Body::decode(raw).unwrap() {
                Body::Ask(q) => {
                    assert_eq!(q.title, "fixture");
                    assert_eq!(q.options[0].option_id, "yes");
                    assert_eq!(q.options[1].option_id, "no");
                    assert_eq!(q.options[1].kind.as_deref(), Some("reject_once"));
                    questions.push(q.request_id);
                }
                Body::Resolved(r) => resolved.push(r),
                Body::Text(t, _) => saw_text |= t == "answer first",
                _ => {}
            }
        }
        assert!(saw_text);
        assert!(questions.contains(&machine_link::question_key(r#""ask""#)));
        assert!(questions.iter().any(|q| q == "42"));
        assert!(resolved.iter().any(|q| q == "42"));
    }
}
