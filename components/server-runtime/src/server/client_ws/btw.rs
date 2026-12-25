use super::{AgentCommand, AppState, Inbound};
use crate::core::Hub;
use crate::prompt_origin::RequestCaller;
use crate::remote_runtime::btw::Gate;
use crate::runtime_wire::BtwEventPayload;
use crate::server::provider_accounts::controls::side_question;
use crate::server::{PluginFenceState, provider_fence_key_for_session, provider_fence_refusal};
use std::collections::HashMap;
use std::sync::Arc;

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

/// Why the plugin of `session` takes no work now.
fn fenced(
    hub: &Hub,
    fences: &HashMap<(String, String), PluginFenceState>,
    session: &str,
) -> Option<&'static str> {
    let fence = fences.get(&provider_fence_key_for_session(hub, session)?)?;
    provider_fence_refusal(*fence)
}

/// The last look before a question goes to the Machine, for every Provider.
pub(in crate::server) fn send_gate(state: &Arc<AppState>) -> Gate {
    let weak = Arc::downgrade(state);
    let account = side_question::send_gate(&state.accounts);
    Arc::new(move |session, request, conversation| {
        let state = weak.upgrade().ok_or("Matrix is stopping")?;
        let refusal = fenced(&state.hub, &state.plugin_lifecycle_fences.read(), session);
        if let Some(refusal) = refusal {
            return Err(refusal.into());
        }
        account(session, request, conversation)
    })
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
            if let Some(refusal) = fenced(&state.hub, &fences, session) {
                return Err(refusal.into());
            }
            side_question::begin(accounts, session, request, conversation)?;
            let sent = state.supervisor.send(session, command);
            if sent.is_err() {
                side_question::unsent(accounts, session, request, conversation);
            }
            sent
        }
        AgentCommand::BtwDiscard { ref command_id, .. } => {
            side_question::cleared(accounts, session, conversation, command_id);
            state.supervisor.send(session, command)
        }
        _ => state.supervisor.send(session, command),
    }
}
