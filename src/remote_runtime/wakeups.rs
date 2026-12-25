//! The wakeup that an agent asks for with `ScheduleWakeup`.

use super::{Hub, RuntimeEvent};
use crate::matrix_session_rules::session::Asked;

/// The Claude CLI wakes itself: a prompt of Matrix would be a second one.
fn wakes_itself(provider: &str) -> bool {
    crate::account_controls::custody_family(provider) == "anthropic"
}

/// `apply_event`, but a request for a wakeup keeps where the worker made it.
pub(super) fn apply(hub: &Hub, (session, epoch): &(String, String), seq: u64, event: RuntimeEvent) {
    let RuntimeEvent::ScheduleWakeup {
        delay_seconds,
        prompt,
    } = event
    else {
        return super::apply_event(hub, session, event);
    };
    let epoch = epoch.clone();
    ask(hub, session, Asked { epoch, seq }, delay_seconds, prompt);
}

fn ask(hub: &Hub, session: &str, asked: Asked, delay_seconds: i64, prompt: String) {
    if !hub.accepts_runtime_projection(session) {
        return;
    }
    // A session ID nobody owns yet must not hold a future turn for its owner.
    let Some(info) = hub.session_info(session) else {
        return;
    };
    if wakes_itself(&info.meta.provider) {
        tracing::debug!(%session, "the agent wakes itself");
        return;
    }
    let at_ms = crate::scheduler::fire_at_from_delay(delay_seconds);
    hub.schedule_asked_wakeup(session, at_ms, prompt, Some(asked));
}
