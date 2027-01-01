//! The content of a prompt or a steer, as the agent takes it.

use super::{AgentCommand, ContentBlock, Shared};

pub(super) fn turn_prompt_command(
    turn_id: &str,
    command_id: &str,
    acknowledged_uncertain_sequence: Option<u64>,
    blocks: Vec<agent_client_protocol::v1::schema::ContentBlock>,
    cmid: Option<String>,
) -> AgentCommand {
    AgentCommand::TurnPrompt {
        turn_id: turn_id.to_owned(),
        command_id: command_id.to_owned(),
        acknowledged_uncertain_sequence,
        blocks,
        cmid,
    }
}

pub(super) fn parse_steer_blocks(
    content: Vec<serde_json::Value>,
) -> Result<Vec<ContentBlock>, &'static str> {
    let blocks = content
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<ContentBlock>, _>>()
        .map_err(|_| "invalid steering content")?;
    if blocks.is_empty() {
        return Err("empty steering content");
    }
    Ok(blocks)
}

pub(super) fn decoded_prompt(
    shared: &Shared,
    content: Vec<serde_json::Value>,
    echo_artifacts: bool,
) -> Vec<ContentBlock> {
    if echo_artifacts {
        shared.remember_echo_artifacts(&content);
    }
    if let Some(observer) = &shared.request_observer {
        observer.prompt(&content);
    }
    content
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect()
}
