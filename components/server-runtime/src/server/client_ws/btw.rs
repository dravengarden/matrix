use super::{AgentCommand, AppState, Inbound};
use crate::runtime_wire::BtwEventPayload;

pub(in crate::server) fn handle(state: &AppState, cmd: Inbound) -> Result<(), String> {
    let command_id = cowboy::model::short_id::mint_m("btw");
    let (session, request, conversation, command) = match cmd {
        Inbound::BtwAsk {
            session_id,
            request_id,
            conversation_id,
            question,
            history,
        } => {
            if question.trim().is_empty()
                || question.len() > 65536
                || history.len() > 64
                || history
                    .iter()
                    .map(|e| e.question.len() + e.answer.len())
                    .sum::<usize>()
                    > 1024 * 1024
            {
                return Err("Invalid side question or history".into());
            }
            (
                session_id,
                request_id.clone(),
                conversation_id.clone(),
                AgentCommand::BtwAsk {
                    command_id,
                    request_id,
                    conversation_id,
                    question,
                    history,
                },
            )
        }
        Inbound::BtwCancel {
            session_id,
            request_id,
            conversation_id,
        } => (
            session_id,
            request_id.clone(),
            conversation_id.clone(),
            AgentCommand::BtwCancel {
                command_id,
                request_id,
                conversation_id,
            },
        ),
        Inbound::BtwDiscard {
            session_id,
            conversation_id,
        } => (
            session_id,
            String::new(),
            conversation_id.clone(),
            AgentCommand::BtwDiscard {
                command_id,
                conversation_id,
            },
        ),
        _ => unreachable!("side question command"),
    };
    if conversation.trim().is_empty()
        || conversation.len() > 256
        || request.len() > 256
        || (request.trim().is_empty() && !matches!(command, AgentCommand::BtwDiscard { .. }))
    {
        return Err("Invalid side question identifiers".into());
    }
    // A side question reaches a live worker without the launch gate.
    let held = matches!(command, AgentCommand::BtwAsk { .. })
        .then(|| crate::server::provider_accounts::controls::claude_hold(&state.accounts, &session))
        .flatten();
    let sent = match held {
        Some(reason) => Err(reason),
        None => state.supervisor.send(&session, command),
    };
    if let Err(message) = sent {
        state.hub.btw_event(
            &session,
            request,
            conversation,
            BtwEventPayload::Error {
                message,
                cause: None,
            },
        );
    }
    Ok(())
}
