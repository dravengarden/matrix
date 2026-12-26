//! Notices that are in the Home ledger. Only their actor tells the session, so what
//! the Hub still has of them is an old copy.
use super::{DispatchGate, Hub, NoticeKind, Store, wait_for};
use crate::store::notices::ledger::moves;

/// Every notice in the ledger is its actor's, and the actor goes on by itself. Only
/// copies that a restored queue still has are left to remove. `true` when something has
/// to be tried again.
pub(super) async fn recover(hub: &Hub, store: &Store) -> bool {
    let mut again = false;
    // The dispatcher would never get a claim for these copies.
    for (session, delivery) in hub.queued_call_notices() {
        if !NoticeKind::from_cmid(&delivery).is_some_and(moves) {
            continue;
        }
        match store.notice_past_the_hub(&session, &delivery).await {
            Ok(true) => again |= !drop_copy(hub, &session, &delivery),
            Ok(false) => {}
            Err(_) => again = true,
        }
    }
    again
}

/// Remove the copy and nothing else of that queue. `false` if a hold keeps it there.
fn drop_copy(hub: &Hub, session: &str, delivery: &str) -> bool {
    if NoticeKind::from_cmid(delivery).is_some_and(NoticeKind::rebindable) {
        // A message of a client with the same ID stays.
        hub.remove_trusted_queued_by_cmid(session, delivery)
            || !hub.has_trusted_queued_cmid(session, delivery)
    } else {
        hub.remove_queued_by_cmid(session, delivery)
            || hub.queued_row_id_by_cmid(session, delivery).is_none()
    }
}

/// What the dispatcher does with the copy of a notice that is in the Home ledger. It
/// sends none. One that shows up only after the recovery goes, too, or the messages
/// behind it would wait for ever. `None`: the main Store decides.
pub(super) async fn gate(
    hub: &Hub,
    store: &Store,
    session: &str,
    delivery: &str,
) -> Option<DispatchGate> {
    let kind = NoticeKind::from_cmid(delivery).filter(|kind| moves(*kind))?;
    if !store.notices_tell_themselves().await.unwrap_or(false) {
        return None;
    }
    let foreign = kind.rebindable()
        && hub.has_foreign_queued_cmid(session, delivery)
        && !hub.has_trusted_queued_cmid(session, delivery);
    if foreign {
        return None;
    }
    Some(match store.notice_past_the_hub(session, delivery).await {
        Ok(true) => DispatchGate::DropDuplicate,
        Ok(false) => wait_for("the ledger does not have the completion notice"),
        Err(error) => wait_for(&format!("completion notices are unavailable: {error}")),
    })
}
