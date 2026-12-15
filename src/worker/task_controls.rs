use super::{AgentCommand, Frame, Shared, WorkerCommand, mpsc};

pub(super) fn stop(
    shared: &Shared,
    tx: Option<&mpsc::UnboundedSender<AgentCommand>>,
    command: WorkerCommand,
) -> Frame {
    let (id, command) = match command {
        WorkerCommand::CancelSubagent {
            command_id,
            subagent_session_id,
        } => (
            command_id,
            AgentCommand::CancelSubagent {
                subagent_session_id,
            },
        ),
        WorkerCommand::CancelAcpTerminal { command_id, target } => {
            let snapshot = shared.snapshot();
            if snapshot.worker_epoch != target.worker_epoch
                || snapshot.drain_requested
                || shared.managed_read_only()
                || !shared.workspace_is_current()
            {
                return command_ack(
                    shared,
                    command_id,
                    false,
                    Some("terminal assignment expired".into()),
                );
            }
            (
                command_id.clone(),
                AgentCommand::CancelAcpTerminal { command_id, target },
            )
        }
        _ => unreachable!("task stop command"),
    };
    if !shared.mark_command(&id) {
        return command_ack(shared, id, true, Some("duplicate".into()));
    }
    forward(shared, tx, id, Some(command))
}

pub(super) fn forward(
    shared: &Shared,
    tx: Option<&mpsc::UnboundedSender<AgentCommand>>,
    command_id: String,
    agent_command: Option<AgentCommand>,
) -> Frame {
    let sent = match (agent_command, tx) {
        (Some(command), Some(tx)) => shared.forward(tx, command),
        (Some(_), None) => false,
        (None, _) => true,
    };
    if sent {
        command_ack(shared, command_id, true, None)
    } else {
        // A reconnect may safely retry a command that never reached ACP.
        // TurnStarted is deferred until ACP acquires `prompt_lock`, so a failed
        // forward never leaves a stale Busy state or clobbers a clean recycle.
        shared.unmark_command(&command_id);
        shared.remove_prompt_command_id(&command_id);
        shared.retire_accepted_unstarted_prompt(&command_id);
        command_ack(
            shared,
            command_id,
            false,
            Some("ACP command loop is closed".to_owned()),
        )
    }
}

pub(super) fn btw(
    shared: &Shared,
    tx: Option<&mpsc::UnboundedSender<AgentCommand>>,
    command: WorkerCommand,
) -> Frame {
    let (id, command) = match command {
        WorkerCommand::BtwAsk {
            command_id,
            request_id,
            conversation_id,
            question,
            history,
        } => (
            command_id.clone(),
            AgentCommand::BtwAsk {
                command_id,
                request_id,
                conversation_id,
                question,
                history,
            },
        ),
        WorkerCommand::BtwCancel {
            command_id,
            request_id,
            conversation_id,
        } => (
            command_id.clone(),
            AgentCommand::BtwCancel {
                command_id,
                request_id,
                conversation_id,
            },
        ),
        WorkerCommand::BtwDiscard {
            command_id,
            conversation_id,
        } => (
            command_id.clone(),
            AgentCommand::BtwDiscard {
                command_id,
                conversation_id,
            },
        ),
        _ => unreachable!("side question"),
    };
    if shared.managed_read_only()
        || !shared.workspace_is_current()
        || shared.snapshot.lock().btw.is_none()
    {
        return command_ack(shared, id, false, Some("Side questions unavailable".into()));
    }
    forward(shared, tx, id, Some(command))
}

pub(super) fn command_ack(
    shared: &Shared,
    command_id: String,
    accepted: bool,
    reason: Option<String>,
) -> Frame {
    Frame::CommandAck {
        busy: None,
        session_id: shared.session_id.clone(),
        command_id,
        accepted,
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_sink::AgentSink;
    use crate::runtime_wire::{BtwCapabilities, BtwEventPayload};
    #[test]
    fn btw_worker_does_not_sequence_or_replay_private_content() {
        let (shared, _notify) = super::super::shared();
        let sink = super::super::RemoteSink {
            shared: shared.clone(),
        };
        sink.btw_capabilities(
            "sess-1",
            Some(BtwCapabilities {
                supported: true,
                streaming: true,
                multi_turn: true,
                cancel: true,
                promote_native: false,
            }),
        );
        let mut live = shared.btw.subscribe();
        let before = shared.snapshot();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let command = WorkerCommand::BtwAsk {
            command_id: "cmd".into(),
            request_id: "r".into(),
            conversation_id: "c".into(),
            question: "private".into(),
            history: vec![],
        };
        assert!(matches!(
            super::super::handle_command(&shared, &mut Some(tx), command),
            Frame::CommandAck { accepted: true, .. }
        ));
        assert!(matches!(rx.try_recv(), Ok(AgentCommand::BtwAsk { .. })));
        sink.btw_event(
            "sess-1",
            "r",
            "c",
            BtwEventPayload::Delta {
                text: "private".into(),
            },
        );
        assert!(matches!(live.try_recv(), Ok(Frame::BtwEvent { .. })));
        assert!(shared.btw.subscribe().try_recv().is_err());
        assert_eq!(shared.snapshot(), before);
        assert!(shared.outbox.lock().is_empty());
    }
}
