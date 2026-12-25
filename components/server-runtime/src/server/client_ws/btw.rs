use super::{AgentCommand, AppState, Inbound};
use crate::prompt_origin::RequestCaller;
use crate::runtime_wire::BtwEventPayload;
use crate::server::provider_accounts::controls::side_question;
use crate::server::{provider_fence_key_for_session, provider_fence_refusal};

pub(in crate::server) fn handle(
    state: &AppState,
    caller: &RequestCaller,
    cmd: Inbound,
) -> Result<(), String> {
    // Clearing one also says that a person has seen how it ended.
    if !matches!(caller, RequestCaller::Person) {
        return Err("Only a signed-in person can use side questions".into());
    }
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
    if let Err(message) = send(state, &session, &request, &conversation, command) {
        state.hub.btw_event(
            &session,
            request,
            conversation,
            BtwEventPayload::Error { message },
        );
    }
    Ok(())
}

/// A side question reaches a live worker without the gates of the queue and of
/// a launch, so what they refuse is refused here.
fn send(
    state: &AppState,
    session: &str,
    request: &str,
    conversation: &str,
    command: AgentCommand,
) -> Result<(), String> {
    let accounts = &state.accounts;
    match command {
        AgentCommand::BtwAsk { .. } => {
            let fences = state.plugin_lifecycle_fences.read();
            if let Some(refusal) = provider_fence_key_for_session(&state.hub, session)
                .as_ref()
                .and_then(|key| fences.get(key))
                .and_then(|fence| provider_fence_refusal(*fence))
            {
                return Err(refusal.into());
            }
            side_question::begin(accounts, session, request, conversation)?;
            let sent = state.supervisor.send(session, command);
            if sent.is_err() {
                side_question::unsent(accounts, session, request, conversation);
            }
            sent
        }
        AgentCommand::BtwDiscard { .. } => {
            let sent = state.supervisor.send(session, command);
            side_question::cleared(accounts, session, conversation, sent.is_ok());
            sent
        }
        _ => state.supervisor.send(session, command),
    }
}
