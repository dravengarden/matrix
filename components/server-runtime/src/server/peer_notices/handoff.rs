//! A Replace moves outstanding work to the new session: watches follow it
//! from inside their own task, and completion notices the old agent never took
//! are relayed. Nothing here starts a turn of the replaced agent.
use super::*;
use crate::store::agent_api_operations::peer_watches::{PeerWatchAdmissionMode, PeerWatchRetarget};
use crate::{core::WorkOwner, model::QueuedMessage, store::NoticeDeliveryState};
use sha2::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Retarget {
    Moved,
    /// The new session watches the same prompt already.
    Duplicate,
    /// The Store or the new session is unavailable; the next poll retries.
    Later,
}

/// The watch poll, cut short when a session was just replaced.
pub(super) async fn poll(
    state: &AppState,
    deadline: DeadlineClock,
    window: &mut Option<inline::Window>,
) -> bool {
    tokio::select! {
        live = inline::poll(deadline, window) => live,
        () = state.peer_watches.handoff() => DeadlineClock::now() < deadline,
    }
}

/// Follow the sender's work to the session that took it over, if any. Returns
/// whether that session watches the same prompt already, so this watch ends.
pub(super) async fn duplicate(
    state: &AppState,
    registration: &registry::Registration,
    record: &mut PeerWatch,
    reminders: &mut Reminders,
) -> bool {
    let Some(successor) = state.hub.handoff_successor(&record.sender) else {
        return false;
    };
    reminders
        .release(&state.hub, state.store.as_ref(), &record.sender)
        .await;
    retarget(state, registration, record, &successor).await == Retarget::Duplicate
}

/// Move an unsettled watch to `successor`. Only the watch's own task calls
/// this, so its record has one writer.
async fn retarget(
    state: &AppState,
    registration: &registry::Registration,
    record: &mut PeerWatch,
    successor: &str,
) -> Retarget {
    let moved = in_ledger::moved(state).await;
    if moved.is_none() {
        return Retarget::Later;
    }
    if let (Some(store), Some(true)) = (&state.store, moved) {
        // If the new session has the same watch already, its actor keeps that one.
        match in_ledger::hand_over(&state.hub, store, record, successor).await {
            Ok(Some(born_ms)) => record.sender_created_at_ms = Some(born_ms),
            Ok(None) => return Retarget::Later,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(sender = %record.sender, successor, error, "peer watch handoff will retry");
                return Retarget::Later;
            }
        }
    } else if let Some(store) = &state.store {
        let given = match state.hub.work_owner(successor) {
            WorkOwner::Hub => store.retarget_peer_watch(record, successor).await,
            WorkOwner::Actor => leased::hand_over(state, store, record, successor).await,
            WorkOwner::Nobody => Ok(PeerWatchRetarget::Unavailable),
        };
        let outcome = match given {
            // A watch whose restart record is gone gets one for its new sender.
            Ok(PeerWatchRetarget::Missing) => {
                let moved = PeerWatch {
                    sender: successor.to_owned(),
                    ..record.clone()
                };
                leased::admit(state, store, &moved, PeerWatchAdmissionMode::Recovery)
                    .await
                    .map(|admission| match admission {
                        PeerWatchAdmission::Admitted => None,
                        _ => Some(Retarget::Later),
                    })
            }
            Ok(PeerWatchRetarget::Moved {
                sender_created_at_ms,
            }) => {
                record.sender_created_at_ms = Some(sender_created_at_ms);
                Ok(None)
            }
            Ok(PeerWatchRetarget::Duplicate) => Ok(Some(Retarget::Duplicate)),
            Ok(PeerWatchRetarget::Unavailable) => Ok(Some(Retarget::Later)),
            Err(error) => Err(error),
        };
        match outcome {
            Ok(None) => {}
            Ok(Some(stopped)) => return stopped,
            Err(error) => {
                tracing::warn!(sender = %record.sender, successor, %error, "peer watch handoff will retry");
                return Retarget::Later;
            }
        }
    }
    tracing::info!(from = %record.sender, to = successor, target = %record.target, "peer watch moved with its replaced session");
    let old = std::mem::replace(&mut record.sender, successor.to_owned());
    leased::changed(state, &[&old]).await;
    registration.retarget(successor);
    session_context::settlement::wake();
    Retarget::Moved
}

/// The same relay of one notice always has the same identity, so a crash
/// between its two commits repeats the first one as a no-op.
fn relay_cmid(source: &str, cmid: &str, successor: &str) -> String {
    let hash = sha2::Sha256::digest(
        serde_json::to_vec(&(source, cmid, successor)).expect("notice identity serializes"),
    );
    format!(
        "{}moved:{successor}:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        &format!("{hash:x}")[..24]
    )
}

fn relay_text(source: &str, text: &str) -> String {
    const PREFIX: &str = "[Matrix] For the session you took over";
    if text.starts_with(PREFIX) {
        return text.to_owned();
    }
    format!("{PREFIX} ({source}), which never saw this notice:\n\n{text}")
}

/// The notices that wait in the queue of `source`, wherever it is.
fn waiting_rows(hub: &Hub, source: &str, at_actor: bool) -> Vec<QueuedMessage> {
    if !at_actor {
        return hub.undelivered_notice_rows(source);
    }
    let (mut queue, _) = hub.queue_and_drafts(source, |_| true).unwrap_or_default();
    let notice = |row: &QueuedMessage| {
        let cmid = row.cmid.as_deref();
        cmid.is_some_and(crate::agent_model::is_runtime_ledger_notice_cmid)
    };
    queue.retain(notice);
    queue
}

/// Relay every notice `source` never took to `successor`: first a durable
/// copy there, then the settlement of the original. Returns whether none is
/// left. A notice being dispatched stays with the turn that took it.
pub(in crate::server) async fn relay_notices(
    state: &AppState,
    source: &str,
    successor: &str,
) -> anyhow::Result<bool> {
    let owner = state
        .hub
        .session_info(source)
        .and_then(|info| info.meta.owner_user_id);
    let at_actor = match state.hub.work_owner(source) {
        WorkOwner::Hub => false,
        WorkOwner::Actor => true,
        WorkOwner::Nobody => anyhow::bail!("nobody has the replaced session now"),
    };
    for row in waiting_rows(&state.hub, source, at_actor) {
        let Some(cmid) = row.cmid.as_deref() else {
            continue;
        };
        let waiting = match &state.store {
            Some(store) => {
                match managed_calls::handed_off_notice(store, source, cmid).await? {
                    managed_calls::HandedOff::Busy => continue,
                    // A reminder's watch moved too and repeats it if needed.
                    managed_calls::HandedOff::Stale => false,
                    managed_calls::HandedOff::Waiting => true,
                }
            }
            None => true,
        };
        if waiting {
            let relayed = relay_cmid(source, cmid, successor);
            let text = relay_text(source, &row.text);
            if let Some(store) = &state.store {
                let spec = durable::Spec {
                    sender: successor,
                    owner: owner.as_deref(),
                    cmid: &relayed,
                    kind: crate::store::PeerNoticeKind::Single,
                    member_keys: Vec::new(),
                    startup_failure_json: None,
                    text: &text,
                    watches: Vec::new(),
                };
                let guard = recovery::begin_confirmed_notice(&state.hub, successor).await;
                let staged = durable::stage(&state.hub, store, &guard, &spec).await?;
                drop(guard);
                if let durable::Staged::Queued { row_id } = staged {
                    recovery::wake_confirmed_notice(&state.hub, successor, &row_id);
                } else if matches!(staged, durable::Staged::Told) {
                    leased::changed(state, &[successor]).await;
                } else if store.peer_notice(successor, &relayed).await?.is_none() {
                    // It went to Trash meanwhile: keep the original for the next one.
                    anyhow::bail!("the session that took over cannot receive notices");
                }
            } else if let Some(key) = relayed.strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX) {
                state.hub.submit_peer_notice(successor, key, text);
            }
        }
        match &state.store {
            Some(store) if at_actor => {
                let because = (NoticeDeliveryState::Unknown, "handed_off");
                let desk = leased::desk(state);
                if !leased::take_back(&desk, store, source, cmid, because).await? {
                    continue; // The turn that took it owns the outcome.
                }
            }
            Some(store) => {
                managed_calls::settle_handed_off_notice(&state.hub, store, source, cmid).await?;
            }
            None => {
                state.hub.remove_queued_by_cmid(source, cmid);
            }
        }
        tracing::info!(from = %source, to = successor, cmid, "completion notice moved with its replaced session");
    }
    Ok(!state.hub.has_runtime_ledger_notice_queued(source))
}

#[cfg(test)]
pub(super) async fn moves_for_test(
    state: &AppState,
    registration: &registry::Registration,
    record: &mut PeerWatch,
    successor: &str,
) -> bool {
    retarget(state, registration, record, successor).await == Retarget::Moved
}

/// A running completion watch, as a delegation leaves one.
#[cfg(test)]
pub(in crate::server) async fn start_watch_for_test(
    state: &Arc<AppState>,
    sender: &str,
    target: &str,
    prompt: &str,
) {
    let owner = state.hub.session_info(sender).unwrap().meta.owner_user_id;
    let watch = Watch::new(sender.into(), owner, target.into(), prompt.into(), false);
    let store = state.store.as_ref().unwrap();
    assert_eq!(
        recovery::persist(store, &watch.record).await,
        Some(PeerWatchAdmission::Admitted)
    );
    let registration =
        registry::Registration::new(Arc::clone(state), reserve().unwrap().unwrap(), &watch);
    let deadline = DeadlineClock::now() + MAX_WATCH;
    spawn_watch(state, registration, watch, deadline, false, None);
}

#[cfg(test)]
pub(in crate::server) async fn notice_for_test(
    state: &AppState,
    session: &str,
    key: &str,
    text: &str,
) {
    let owner = state.hub.session_info(session).unwrap().meta.owner_user_id;
    let cmid = format!("{}{key}", crate::agent_model::PEER_NOTICE_PREFIX);
    let spec = durable::Spec {
        sender: session,
        owner: owner.as_deref(),
        cmid: &cmid,
        kind: crate::store::PeerNoticeKind::Single,
        member_keys: Vec::new(),
        startup_failure_json: None,
        text,
        watches: Vec::new(),
    };
    let guard = recovery::begin_confirmed_notice(&state.hub, session).await;
    let store = state.store.as_ref().unwrap();
    let staged = durable::stage(&state.hub, store, &guard, &spec)
        .await
        .unwrap();
    assert!(matches!(staged, durable::Staged::Queued { .. }));
}
