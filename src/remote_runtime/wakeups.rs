//! The wakeup that an agent asks for with `ScheduleWakeup`.

use super::{Hub, RuntimeEvent};
use crate::matrix_session_rules::session::Asked;

/// `apply_event`, but a request for a wakeup keeps where the worker made it.
pub(super) fn apply(
    hub: &Hub,
    (session, epoch): &(String, String),
    seq: u64,
    event: RuntimeEvent,
) -> Option<Box<crate::core::ActorReport>> {
    let RuntimeEvent::ScheduleWakeup {
        delay_seconds,
        prompt,
    } = event
    else {
        super::apply_event(hub, session, event);
        return None;
    };
    if !hub.accepts_runtime_projection(session) {
        return None;
    }
    // A session ID nobody owns yet must not hold a future turn for its owner.
    hub.session_info(session)?;
    if hub.wakes_itself(session) {
        tracing::debug!(%session, "the agent wakes itself");
        return None;
    }
    let at_ms = crate::scheduler::fire_at_from_delay(delay_seconds);
    let asked = Asked {
        epoch: epoch.clone(),
        seq,
    };
    hub.schedule_asked_wakeup(session, at_ms, prompt, Some(asked))
}
