use super::{Broker, Frame, WorkerCommand};

pub(super) fn stop(broker: &Broker, session_id: String, command: WorkerCommand) {
    let (id, rejection) = match &command {
        WorkerCommand::CancelSubagent { command_id, .. } => (
            command_id.clone(),
            "this worker cannot stop a single subagent",
        ),
        WorkerCommand::CancelAcpTerminal { command_id, .. } => {
            (command_id.clone(), "the terminal's worker is unavailable")
        }
        _ => unreachable!("task stop command"),
    };
    // A task belongs to its live worker. Never queue a task stop for a
    // different worker or send the variant to a decoder that predates it.
    let sent = broker
        .workers
        .lock()
        .get(&session_id)
        .is_some_and(|worker| {
            let supports = match &command {
                WorkerCommand::CancelSubagent { .. } => worker.snapshot.supports_subagent_cancel,
                WorkerCommand::CancelAcpTerminal { target, .. } => {
                    worker.negotiated_protocol
                        >= crate::runtime_wire::ACP_TERMINAL_CANCEL_PROTOCOL_VERSION
                        && worker.welcomed
                        && !worker.crashed_drain_fenced
                        && worker.snapshot.has_connected_owner()
                        && !worker.snapshot.drain_requested
                        && worker.epoch == target.worker_epoch
                }
                _ => false,
            };
            supports
                && worker
                    .tx
                    .send(Frame::WorkerCommand {
                        session_id: session_id.clone(),
                        command,
                    })
                    .is_ok()
        });
    if !sent {
        broker.send_controller(Frame::CommandAck {
            busy: None,
            session_id,
            command_id: id,
            accepted: false,
            reason: Some(rejection.into()),
        });
    }
}

/// A side exchange belongs only to the live worker that advertised it.
pub(super) fn btw(broker: &Broker, command: super::CoreCommand) {
    use super::CoreCommand;
    let (session_id, epoch, id, command) = match command {
        CoreCommand::BtwAsk {
            session_id,
            worker_epoch,
            command_id,
            request_id,
            conversation_id,
            question,
            history,
        } => (
            session_id,
            worker_epoch,
            command_id.clone(),
            WorkerCommand::BtwAsk {
                command_id,
                request_id,
                conversation_id,
                question,
                history,
            },
        ),
        CoreCommand::BtwCancel {
            session_id,
            worker_epoch,
            command_id,
            request_id,
            conversation_id,
        } => (
            session_id,
            worker_epoch,
            command_id.clone(),
            WorkerCommand::BtwCancel {
                command_id,
                request_id,
                conversation_id,
            },
        ),
        CoreCommand::BtwDiscard {
            session_id,
            worker_epoch,
            command_id,
            conversation_id,
        } => (
            session_id,
            worker_epoch,
            command_id.clone(),
            WorkerCommand::BtwDiscard {
                command_id,
                conversation_id,
            },
        ),
        _ => unreachable!("side question"),
    };
    let sent = broker
        .workers
        .lock()
        .get(&session_id)
        .is_some_and(|worker| {
            worker.negotiated_protocol >= crate::runtime_wire::BTW_PROTOCOL_VERSION
                && worker.welcomed
                && !worker.crashed_drain_fenced
                && worker.epoch == epoch
                && !worker.snapshot.drain_requested
                && worker.snapshot.has_connected_owner()
                && worker.snapshot.btw.is_some_and(|c| c.supported)
                && worker
                    .tx
                    .send(Frame::WorkerCommand {
                        session_id: session_id.clone(),
                        command,
                    })
                    .is_ok()
        });
    if !sent {
        broker.command_rejected(&session_id, id, "Side question worker unavailable".into());
    }
}
