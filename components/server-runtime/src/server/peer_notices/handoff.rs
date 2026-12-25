//! A Replace moves outstanding work to the new session: watches follow it
//! from inside their own task, and completion notices the old agent never took
//! are relayed. Nothing here starts a turn of the replaced agent.
use super::*;
use crate::core::WorkOwner;
use crate::store::agent_api_operations::peer_watches::{PeerWatchAdmissionMode, PeerWatchRetarget};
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
pub(super) fn relay_cmid(source: &str, cmid: &str, successor: &str) -> String {
    let hash = sha2::Sha256::digest(
        serde_json::to_vec(&(source, cmid, successor)).expect("notice identity serializes"),
    );
    format!(
        "{}moved:{successor}:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        &format!("{hash:x}")[..24]
    )
}

pub(super) fn relay_text(source: &str, text: &str) -> String {
    const PREFIX: &str = "[Matrix] For the session you took over";
    if text.starts_with(PREFIX) {
        return text.to_owned();
    }
    format!("{PREFIX} ({source}), which never saw this notice:\n\n{text}")
}

/// The relayed notice for `successor`. False: that session cannot receive any.
pub(super) async fn copy(
    state: &AppState,
    store: &Store,
    (successor, owner): (&str, Option<&str>),
    relayed: &str,
    text: &str,
) -> anyhow::Result<bool> {
    let spec = durable::Spec {
        sender: successor,
        owner,
        cmid: relayed,
        kind: crate::store::PeerNoticeKind::Single,
        member_keys: Vec::new(),
        startup_failure_json: None,
        text,
        watches: Vec::new(),
    };
    let guard = recovery::begin_confirmed_notice(&state.hub, successor).await;
    let staged = durable::stage(&state.hub, store, &guard, &spec).await?;
    drop(guard);
    match staged {
        durable::Staged::Queued { row_id } => {
            recovery::wake_confirmed_notice(&state.hub, successor, &row_id);
        }
        durable::Staged::Told => leased::changed(state, &[successor]).await,
        durable::Staged::Settled => {
            return Ok(store.peer_notice(successor, relayed).await?.is_some());
        }
    }
    Ok(true)
}

/// Relay every notice `source` never took to `successor`: first a durable
/// copy there, then the settlement of the original. Returns whether none is
/// left. A notice being dispatched stays with the turn that took it.
pub(in crate::server) async fn relay_notices(
    state: &AppState,
    source: &str,
    successor: &str,
) -> anyhow::Result<bool> {
    match state.hub.work_owner(source) {
        WorkOwner::Hub => {}
        WorkOwner::Actor => return leased::relay::all(state, source, successor).await,
        WorkOwner::Nobody => anyhow::bail!("nobody has the replaced session now"),
    }
    let owner = state
        .hub
        .session_info(source)
        .and_then(|info| info.meta.owner_user_id);
    for row in state.hub.undelivered_notice_rows(source) {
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
                let to = (successor, owner.as_deref());
                if !copy(state, store, to, &relayed, &text).await? {
                    // It went to Trash meanwhile: keep the original for the next one.
                    anyhow::bail!("the session that took over cannot receive notices");
                }
            } else if let Some(key) = relayed.strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX) {
                state.hub.submit_peer_notice(successor, key, text);
            }
        }
        match &state.store {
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
        recovery::persist(state, store, &watch.record).await,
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
