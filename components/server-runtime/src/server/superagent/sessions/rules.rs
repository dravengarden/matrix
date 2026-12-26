//! Read-only decisions. The queue's own rules still decide whether a prompt leaves.
use super::*;
use crate::matrix_session_rules::Status;

pub(super) fn available(meta: &SessionMeta, state: &State) -> bool {
    !meta.system
        && !meta.closing
        && meta.trashed_at_ms.is_none()
        && !meta.is_orchestrated_child()
        && !meta.execution_binding.as_ref().is_some_and(|binding| {
            binding.managed().is_some() || binding.automation_run().is_some()
        })
        && !state.identity.managed
        && !state.identity.automated
        && !state.gate(false).trashed
        && !state.gate(false).changing()
}

pub(super) fn automatic(view: &View<'_>) -> bool {
    let state = &view.state;
    !state.stop_asked
        && !state.waits_for_a_person()
        && !state.holds_unasked_head()
        && view.facts.open
        && !view.facts.unread
        && view.meta.attention.is_empty()
}

// A coordinator can ask for a follow-up inside its own turn. Only the
// target needs an open dispatch slot. A paused or stopped peer still vetoes.
pub(super) fn participates(view: &View<'_>) -> bool {
    use crate::core::Status as Shown;
    !view.state.stop_asked
        && !view.state.is_paused()
        && !view.meta.paused
        && view.state.queue.is_empty()
        && view.meta.attention.is_empty()
        && matches!(view.state.status, Status::Running | Status::Busy)
        && matches!(view.meta.status, Shown::Running | Shown::Busy)
}

pub(super) fn idle(view: &View<'_>) -> bool {
    let state = &view.state;
    automatic(view)
        && !state.is_paused()
        && state.queue.is_empty()
        && state.sent.is_none()
        && state.gate(false).ready(false)
        && super::super::scope::live(view.meta)
}

pub(super) fn pending(view: &View<'_>, epoch: u64, cmid: Option<&str>) -> bool {
    use crate::matrix_session_rules::session::Stage;
    automatic(view)
        && view.state.sent.as_ref().is_some_and(|sent| {
            sent.epoch == epoch
                && sent.item.cmid.as_deref() == cmid
                && !sent.cancelled
                && !sent.over
                && sent.stage == Stage::Leaving
                && (!view.state.is_paused()
                    || (sent.requested && sent.item.by.as_ref().is_some_and(Origin::is_owner)))
        })
}

pub(super) fn pair(target: &View<'_>, peer: &View<'_>, pair: &DispatchContext) -> bool {
    participants(target, peer, pair) && idle(target) && participates(peer)
}

pub(super) fn participants(target: &View<'_>, peer: &View<'_>, pair: &DispatchContext) -> bool {
    pair.target() != pair.peer()
        && !pair.owner.is_empty()
        && pair.target() == target.meta.id
        && pair.peer() == peer.meta.id
        && [target, peer]
            .into_iter()
            .all(|v| v.meta.owner_user_id.as_deref() == Some(pair.owner.as_str()))
}

/// The maintenance scheduler alone marks slow retries due. Recompute every
/// queue field here. Never turn a stale request into a new explicit send.
pub(super) fn maintenance(
    view: &View<'_>,
    admitted: &ActorHead,
    waits: bool,
) -> Option<ActorDrain> {
    let mut head = view.head()?;
    if !automatic(view) {
        return None;
    }
    head.slow = head.refused && !head.requested && admitted.slow;
    (&head == admitted && head.goes(waits)).then(|| head.drain(&view.meta.id, waits))
}
