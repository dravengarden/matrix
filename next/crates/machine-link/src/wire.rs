//! Runtime handshake shape from 68e580ad7ad79c634f211474a3e522253b27a265.
//! The inner broker protocol has a version independent of the machine.
use crate::{Action, Error, Request, View};
use machine_wire::{CoreCommand, DeliveryTarget, Frame, MachineFrame, WorkerSnapshot, WorkerState};

pub use machine_wire::RUNTIME_PROTOCOL_VERSION as RUNTIME;
pub fn hello() -> MachineFrame {
    runtime(Frame::Hello {
        role: machine_wire::PeerRole::Core,
        min_protocol: RUNTIME,
        max_protocol: RUNTIME,
        build: env!("CARGO_PKG_VERSION").into(),
        session_id: None,
        worker_epoch: None,
        generation: None,
        executable: None,
        fallback_for: None,
        outer_machine_protocol: Some(machine_wire::MACHINE_PROTOCOL_VERSION),
        post_edit_http: false,
        accepted_crashed_drain: None,
        reports_worker_pins: false,
    })
}
pub fn runtime(frame: Frame) -> MachineFrame {
    MachineFrame::Runtime { frame }
}

pub fn live(worker: &WorkerSnapshot) -> bool {
    worker.state != WorkerState::Exited
        && worker.worker_epoch != format!("broker-{}", worker.session_id)
}

/// A drain only schedules the replacement of a worker at its next safe
/// boundary. Its turn stays its own, but only these workers take more for it.
pub fn takes_more(worker: &WorkerSnapshot) -> bool {
    !worker.drain_requested || worker.delivery_controls.version >= 2
}

/// Work in the background keeps a worker that is to be replaced: its Machine
/// waits for the end of that work, and gives it prompts until then.
pub fn stays(worker: &WorkerSnapshot) -> bool {
    let pins = if worker.reports_worker_pins {
        worker.worker_pinned_background_tasks
    } else {
        worker.background_tasks
    };
    worker.drain_requested && pins != Some(0)
}

/// What the first look at a prompt found. A later look uses it again.
#[derive(Default)]
pub struct Found {
    pub trace: Option<machine_wire::TraceCarrier>,
    /// Questions whose turns ended. That does not change again.
    pub ended: Option<Vec<String>>,
    /// What a person looked at before. Only an End adds to it, and that closes
    /// the prompt. A later look holds the ledger and may not ask it.
    pub reviewed: Option<Option<u64>>,
}

pub fn reviewed(ledger: &impl crate::Ledger, session: &str, worker: &str) -> Option<u64> {
    ledger.execution()?.reviewed(session, worker)
}

pub fn hibernate(session_id: String, command_id: String, worker: String) -> CoreCommand {
    CoreCommand::HibernateSession {
        ended_questions: None,
        expected_worker_epoch: Some(worker),
        session_id,
        command_id,
    }
}

pub fn command(
    ledger: &impl crate::Ledger,
    req: &Request,
    stream: &View,
    snapshot: Option<&WorkerSnapshot>,
    found: &Found,
) -> Result<String, Error> {
    let session_id = req.attempt.session.clone();
    let command_id = req.attempt.attempt_id.clone();
    let command = if req.action == Action::Start {
        if snapshot.is_some_and(live) || stream.binding.worker.is_some() {
            return Err(Error::Conflict);
        }
        // EnsureSession has no command ID. A snapshot cannot prove this call.
        CoreCommand::EnsureSession {
            session: stream.binding.launch.clone(),
        }
    } else if req.action == Action::Hibernate
        && (stream.unreachable || stream.binding.worker.is_none())
        && !snapshot.is_some_and(live)
    {
        hibernate(session_id, command_id, stream.end_epoch())
    } else {
        let s = snapshot.ok_or(Error::Stale)?;
        if !stream.accepts(s)
            || s.last_runtime_seq != stream.cursor()
            || (s.uncertain_effect.is_some()
                && !matches!(req.action, Action::Cancel | Action::Hibernate))
            || (s.drain_requested
                && !match req.action {
                    Action::Cancel | Action::Permission { .. } => true,
                    // A credential roll also marks crashed workers. Only the
                    // epoch-checked DrainCrashedWorker below can remove one.
                    Action::Hibernate => {
                        stream.crashed
                            && s.state == WorkerState::Crashed
                            && stream.binding.launch.provider == "codex"
                            && ledger
                                .one_sign_in("codex", &stream.binding.launch.provider_account_id)
                    }
                    Action::Steer { .. } | Action::Wrap { .. } => takes_more(s),
                    Action::Prompt(_) => stays(s),
                    _ => false,
                })
            || (stream.crashed && req.action != Action::Hibernate)
            || !matches!(
                s.state,
                WorkerState::Running | WorkerState::Busy | WorkerState::Crashed
            ) && !(s.state == WorkerState::Draining && stays(s))
        {
            return Err(Error::Stale);
        }
        let worker_epoch = s.worker_epoch.clone();
        let idle = stream.turn().is_none()
            && matches!(s.state, WorkerState::Running | WorkerState::Draining)
            && s.current_turn_id.is_none()
            && s.pending_prompt_count == 0
            // Cancel can end the turn without PermissionResolved. Even a
            // fresh inventory can still list those requests. The Machine
            // rechecks the exact epoch, cursor and list under its dispatch lock.
            && (s.pending_permissions.is_empty()
                || (matches!(req.action, Action::Prompt(_) | Action::Hibernate)
                    && stream.permissions.is_empty()
                    && match &found.ended {
                        Some(ended) => s.pending_permissions.iter().all(|q| ended.contains(q)),
                        None => ledger.questions_ended(stream, &s.pending_permissions)?,
                    }));
        let acknowledged = if req.action == Action::Hibernate
            && let Some(effect) = &s.uncertain_effect
        {
            let n = effect.sequence.max(1);
            if !stream
                .drain_ack
                .as_ref()
                .is_some_and(|(id, seq)| id == &command_id && *seq == n)
            {
                return Err(Error::Stale);
            }
            n
        } else {
            // The worker itself still has what was acknowledged before.
            found
                .reviewed
                .unwrap_or_else(|| reviewed(ledger, &session_id, &worker_epoch))
                .unwrap_or(0)
        };
        match &req.action {
            Action::Hibernate
                if s.state == WorkerState::Crashed
                    && !s.crashed_drain_active
                    && stream.permissions.is_empty()
                    && s.current_turn_id.is_none()
                    && stream.end_refusal.is_none()
                    && s.pending_prompt_count == 0
                    && s.pending_permissions.is_empty() =>
            {
                CoreCommand::DrainCrashedWorker {
                    session_id,
                    command_id,
                    worker_epoch,
                    acknowledged_uncertain_sequence: acknowledged,
                }
            }
            _ if s.state == WorkerState::Crashed => return Err(Error::Stale),
            Action::Prompt(text)
                if idle
                    && (!text.is_empty()
                        || matches!(text,crate::Prompt::Attached{blocks,..} if !blocks.is_empty())) =>
            {
                CoreCommand::Prompt {
                    session_id,
                    turn_id: command_id.clone(),
                    cmid: Some(if matches!(text, crate::Prompt::Goal { .. }) {
                        format!("initial:{}", req.attempt.session)
                    } else {
                        command_id.clone()
                    }),
                    command_id,
                    content: text.content(),
                    expected_worker_epoch: Some(worker_epoch),
                    trace: found.trace.clone(),
                    echo_artifacts: false,
                    observe_subagents: ledger.observe_subagents(&stream.binding),
                    acknowledged_uncertain_sequence: (acknowledged > 0).then_some(acknowledged),
                }
            }
            Action::Hibernate
                if idle
                    && stream.permissions.is_empty()
                    && !s.native_cycle_active
                    && s.native_cycle_id.is_none()
                    && (if s.reports_worker_pins {
                        s.worker_pinned_background_tasks
                    } else {
                        s.background_tasks
                    }) == Some(0) =>
            {
                CoreCommand::HibernateSession {
                    ended_questions: (!s.pending_permissions.is_empty())
                        .then(|| (s.last_runtime_seq, s.pending_permissions.clone())),
                    session_id,
                    command_id,
                    expected_worker_epoch: Some(worker_epoch),
                }
            }
            Action::Aside {
                worker,
                question,
                history,
            } if worker == &worker_epoch
                && s.btw
                    .as_ref()
                    .is_some_and(|b| b.supported && (history.is_empty() || b.multi_turn))
                && s.agent_session_id.is_some()
                && !question.trim().is_empty() =>
            {
                CoreCommand::BtwAsk {
                    session_id,
                    worker_epoch,
                    request_id: command_id.clone(),
                    conversation_id: command_id.clone(),
                    command_id,
                    question: question.clone(),
                    history: history.clone(),
                }
            }
            Action::Wrap { worker, turn }
                if worker == &worker_epoch
                    && stream.turn() == Some(turn)
                    && s.current_turn_id.as_ref() == Some(turn)
                    && s.wrap_up_steering
                    && !s.supports_current_turn
                    && !s.native_cycle_active
                    && matches!(s.state, WorkerState::Busy | WorkerState::Running) =>
            {
                CoreCommand::WrapUpHint {
                    session_id,
                    target: machine_wire::DeliveryTarget {
                        worker_epoch,
                        turn_id: turn.clone(),
                    },
                }
            }
            Action::Steer {
                worker,
                turn,
                text,
                checkpoint,
            } if worker == &worker_epoch
                && stream.turn() == Some(turn)
                && s.current_turn_id.as_ref() == Some(turn)
                && s.supports_current_turn
                && (!*checkpoint
                    || (s.delivery_controls.version > 0
                        && s.delivery_controls.next_checkpoint))
                && !s.native_cycle_active
                && !text.trim().is_empty()
                && !text.trim_start().starts_with('/') =>
            {
                CoreCommand::Steer {
                    session_id,
                    worker_epoch,
                    turn_id: turn.clone(),
                    content: vec![serde_json::json!({"type":"text","text":text})],
                    cmid: command_id.clone(),
                    command_id,
                    next_checkpoint: *checkpoint,
                }
            }
            Action::Cancel => {
                let turn_id = stream.turn().ok_or(Error::Stale)?.to_owned();
                CoreCommand::CancelTurn {
                    session_id,
                    command_id,
                    cmid: turn_id.clone(),
                    target: DeliveryTarget {
                        worker_epoch,
                        turn_id,
                    },
                }
            }
            Action::Permission {
                answer,
                request,
                option,
            } if !answer.is_empty() && !option.is_empty() && !request.is_empty() => {
                let mut ids = stream
                    .permissions
                    .iter()
                    .filter(|raw| crate::question_key(raw) == *request);
                let original = ids.next().ok_or(Error::Conflict)?;
                if ids.next().is_some() {
                    return Err(Error::Conflict);
                }
                CoreCommand::Permission {
                    session_id,
                    command_id,
                    request_id: original.clone(),
                    option_id: Some(option.clone()),
                }
            }
            _ => return Err(Error::Conflict),
        }
    };
    let raw = encode(&runtime(Frame::CoreCommand { command }))?;
    if matches!(req.action, Action::Wrap { .. }) && raw.len() > 512 {
        return Err(Error::Limit);
    }
    Ok(raw)
}

pub fn encode(frame: &MachineFrame) -> Result<String, Error> {
    machine_wire::encode(frame).map_err(|_| Error::Protocol)
}
