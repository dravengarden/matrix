//! What the Machine's answer to a command means for the prompt or notice in it.
use super::{
    CoreCommand, Shared, clear_acked_command, is_ambiguous_prompt_rejection,
    is_runtime_ledger_notice_cmid, park_and_retire_ambiguous_pending,
    replacement_worker_superseded_epoch, teardown,
};
use crate::matrix_session_rules::proof::{About, Known, Said, Source, prove};

/// The worker of this notice was replaced while the Machine still had to answer: why the
/// refusal does not give the notice back. Only one that says so proves that the notice
/// reached no worker, and for some accounts a person decides even then.
fn keeps_refused_notice(shared: &Shared, key: &str, reason: Option<&str>) -> Option<String> {
    let command = shared.pending.lock().get(key).cloned()?;
    let CoreCommand::Prompt {
        session_id,
        cmid: Some(cmid),
        ..
    } = &command
    else {
        return None;
    };
    if !is_runtime_ledger_notice_cmid(cmid)
        || !teardown::bound_to_former_worker(shared, session_id, &command)
    {
        return None;
    }
    let why = reason.unwrap_or("the Machine refused the notice without a reason");
    // Without that word it may also be the worker of now that refuses.
    let (source, said) = if why.starts_with("unhanded:") {
        (Source::Machine, Said::NotUsed)
    } else {
        (Source::Unattributed, Said::Refused)
    };
    let known = Known {
        written: true,
        used: shared.hub.is_cmid_already_echoed(session_id, cmid),
        settled: false,
    };
    if !prove(About::Current, source, said, known).permits_another() {
        return Some(why.to_owned());
    }
    teardown::refused_for_a_person(shared, session_id).then(|| {
        format!("{why}; the worker of this notice was replaced, so it is retained as draft")
    })
}

/// Whether the command was written more than once, or last on an earlier connection.
/// A new connection clears `sent`, and keeps `attempted_sends`.
fn was_written_before(shared: &Shared, command_id: &str) -> bool {
    let sent = shared.sent.lock().contains(command_id);
    let attempted = shared.attempted_sends.lock().contains(command_id);
    (attempted && !sent) || shared.retransmitted_sends.lock().contains(command_id)
}

/// What a person reads about a prompt that was refused after it had been written before.
/// Any other command is only refused.
fn refused_after_a_repeat(shared: &Shared, key: &str, reason: Option<&str>) -> Option<String> {
    let pending = shared.pending.lock();
    if !matches!(pending.get(key), Some(CoreCommand::Prompt { .. })) {
        return None;
    }
    let reason = reason.filter(|reason| reason.starts_with("unhanded:"))?;
    Some(format!(
        "the agent may already have this prompt, which was sent before; retained as draft ({reason})"
    ))
}

/// Validate session ownership, park-if-ambiguous, remove from `pending`, clear
/// steering waiters + tracking sets, and reconcile idle guard ONLY if a live
/// replacement worker epoch superseded the prompt's bound epoch.
/// Returns `None` when `command_id` belongs to a different session.
pub(in crate::remote_runtime) fn take_acked_command(
    shared: &Shared,
    session_id: &str,
    command_id: &str,
    accepted: bool,
    reason: Option<&str>,
) -> Option<(Option<CoreCommand>, bool)> {
    let written_before = was_written_before(shared, command_id);
    let kept = (!accepted)
        .then(|| keeps_refused_notice(shared, command_id, reason))
        .flatten();
    let kept = kept.or_else(|| {
        let repeated = written_before.then(|| refused_after_a_repeat(shared, command_id, reason));
        repeated.flatten()
    });
    let ambiguous_entry = {
        let pending = shared.pending.lock();
        if pending.get(command_id).is_some_and(|command| {
            command
                .session_id()
                .is_some_and(|expected| expected != session_id)
        }) {
            tracing::warn!(%command_id, "ignoring mismatched Machine command acknowledgement");
            return None;
        }
        let cmd = pending.get(command_id);
        let version = pending.version(command_id);
        if !accepted
            && (kept.is_some() || is_ambiguous_prompt_rejection(cmd, written_before, reason))
        {
            version.and_then(|v| cmd.cloned().map(|c| (v, c)))
        } else {
            None
        }
    };
    if let Some((version, cmd)) = ambiguous_entry {
        let message = kept
            .as_deref()
            .or(reason)
            .unwrap_or("prompt delivery across worker change is unresolved; retained as draft");
        let replacement = replacement_worker_superseded_epoch(shared, session_id, &cmd);
        park_and_retire_ambiguous_pending(
            shared,
            session_id,
            command_id,
            version,
            cmd.clone(),
            message,
            replacement.as_ref(),
        );
        return Some((Some(cmd), true));
    }
    let command = shared.pending.lock().remove(command_id);
    if !accepted
        && let Some(CoreCommand::Steer { cmid, .. } | CoreCommand::CancelTurn { cmid, .. }) =
            &command
    {
        // A first handoff's negative ACK (or a never-attempted pre-write
        // denial) proves no delivery. Reconnect clears sent but preserves
        // attempted_sends: a new refusal cannot settle an older attempt.
        let refused = matches!(&command, Some(CoreCommand::Steer { .. })) && !written_before;
        settle_rejected_steer(shared, session_id, cmid, refused);
    }
    if (!accepted || reason == Some("duplicate"))
        && matches!(command, Some(CoreCommand::CancelAcpTerminal { .. }))
        && let Some(waiter) = shared
            .steering
            .lock()
            .remove(&(session_id.to_owned(), command_id.to_owned()))
    {
        let _ = waiter.send(if accepted { "unknown" } else { "not_delivered" }.into());
    }
    clear_acked_command(shared, command_id);
    Some((command, false))
}

pub(in crate::remote_runtime) fn settle_rejected_steer(
    shared: &Shared,
    session_id: &str,
    cmid: &str,
    definitive: bool,
) {
    let waiter = shared
        .steering
        .lock()
        .remove(&(session_id.to_owned(), cmid.to_owned()));
    if definitive {
        shared.hub.disarm_pending_echo(session_id, cmid);
    }
    if let Some(waiter) = waiter {
        let _ = waiter.send(
            if definitive {
                "not_delivered"
            } else {
                "unknown"
            }
            .into(),
        );
    }
}
