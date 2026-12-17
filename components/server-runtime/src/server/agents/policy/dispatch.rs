//! Policy admission of one queued prompt. A restriction that cannot be read
//! right now (its Machine is reconnecting, its egress evidence is being
//! renewed) is a wait, not a refusal: the prompt stays queued and maintenance
//! sends it. Nothing is admitted while anything is deferred.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::server) enum Admission {
    Ready,
    /// The condition clears by itself; the reason is shown on the queue.
    Wait(&'static str),
    Refused(String),
}

pub(in crate::server) async fn admit_dispatch(state: &AppState, session: &str) -> Admission {
    let mut pending = live::Resume {
        awaits_renewal: true,
        ..live::Resume::default()
    };
    let cause = match Box::pin(evaluate(state, session, Some(&mut pending))).await {
        Ok(_) if !pending.deferred => return Admission::Ready,
        Ok(_) if pending.disconnected => {
            return Admission::Wait(session_maintenance::MACHINE_CONNECTION_WAIT);
        }
        Ok(_) => return Admission::Wait(session_maintenance::EVIDENCE_WAIT),
        Err(cause) => cause,
    };
    let stale = state.hub.session_info(session).is_some_and(|info| {
        state
            .supervisor
            .placement_policy_replaced(&info.meta.provider, &info.meta.machine_id)
    });
    // Only our own static codes are shown; a Store error can name internals.
    let code = cause.root_cause().to_string();
    let known = code.len() <= 64 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    tracing::warn!(%session, code = if known { &code } else { "internal" }, stale, "queued prompt refused by Session policy");
    Admission::Refused(if stale {
        "the Machine placement policy was replaced; restart the Controller to apply it".into()
    } else if known {
        format!("Session policy refused this message ({code})")
    } else {
        "Session policy unavailable".into()
    })
}
