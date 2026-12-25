//! Watches with a session that has an actor. The row stays in the main Store. Each of
//! the two that has an actor grants a lease before the row is there, and the actor of
//! the sender queues the notice itself. [`follow_all`] repeats whatever a crash broke
//! off. Two sessions of the Hub never come here.
use std::collections::{BTreeSet, HashSet};

use sha2::Digest;

use super::*;
use crate::{
    core::WorkOwner,
    matrix_session_rules::work::{Command, NoticeSource, Role, Work, WorkKind},
    server::{
        managed_calls::moved_session::{
            Admitted, Recorded, admit as admit_with, end,
            follow::{Follower, Row, Waiting},
            untell,
        },
        work_commands::{LEASE_MS, Sessions},
    },
    store::{
        NewPeerNotice, NoticeDeliveryState, PeerNoticeKind,
        agent_api_operations::peer_watches::{Leased, PeerWatchAdmissionMode, PeerWatchRetarget},
    },
};

pub(super) mod relay;

/// Between two looks at all leases and notices.
const ROUND: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Leases {
    follower: Follower,
    /// They have a lease and no row that names the session yet.
    about: parking_lot::Mutex<HashSet<String>>,
    /// Somebody deletes the sender, so nobody looks at the target any more.
    given_up: parking_lot::Mutex<HashSet<String>>,
    /// Held while a notice goes to another session.
    relaying: tokio::sync::Mutex<()>,
}

struct About<'a>(&'a Leases, String);

impl<'a> About<'a> {
    fn new(leases: &'a Leases, work: &Work) -> Self {
        leases.about.lock().insert(work.id.clone());
        Self(leases, work.id.clone())
    }
}

impl Drop for About<'_> {
    fn drop(&mut self) {
        self.0.about.lock().remove(&self.1);
    }
}

/// The sender is not in the ID, so the lease of the target outlasts a handoff.
fn work(record: &PeerWatch) -> Work {
    let key = (&record.target, &record.prompt, &record.generation);
    let key = serde_json::to_vec(&key).expect("the key of a watch serializes");
    Work {
        kind: WorkKind::Watch,
        id: format!("{:x}", sha2::Sha256::digest(key)),
    }
}

pub(super) fn desk(state: &AppState) -> Sessions {
    Sessions(Arc::clone(&state.session_maintenance.commands))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Whether one of the two is held or on its way. Nothing can be said of the watch then.
pub(super) fn waits(hub: &Hub, record: &PeerWatch) -> bool {
    [&record.sender, &record.target]
        .iter()
        .any(|session| hub.work_owner(session) == WorkOwner::Nobody)
}

/// Until somebody has both sessions. Not at a shutdown: the process ends then.
pub(super) async fn until_nobody_waits(state: &AppState, record: &PeerWatch) {
    while waits(&state.hub, record) {
        tokio::time::sleep(POLL).await;
    }
}

/// Whether nobody waits for the outcome any more. Says so only when somebody has both
/// sessions.
pub(super) async fn is_over(state: &AppState, record: &PeerWatch) -> bool {
    until_nobody_waits(state, record).await;
    is_given_up(state, record) || state.hub.status(&record.sender).is_none()
}

/// They reach a session wherever it is.
pub(super) fn reminders(state: &AppState, saved: &[SavedReminder]) -> Reminders {
    let mut reminders = Reminders::from_saved(saved);
    reminders.actors = Some(desk(state));
    reminders
}

/// Whether nobody looks at the target of this watch any more.
pub(super) fn is_given_up(state: &AppState, record: &PeerWatch) -> bool {
    let given_up = state.peer_watches.leased.given_up.lock();
    !given_up.is_empty() && given_up.contains(&work(record).id)
}

pub(super) fn is_all_of_the_hub(state: &AppState, record: &PeerWatch) -> bool {
    let hub = |session: &String| state.hub.work_owner(session) == WorkOwner::Hub;
    hub(&record.sender) && hub(&record.target)
}

/// Record a watch that every session with an actor has agreed to.
pub(super) async fn admit(
    state: &AppState,
    store: &Store,
    record: &PeerWatch,
    mode: PeerWatchAdmissionMode,
) -> anyhow::Result<PeerWatchAdmission> {
    let owners = [&record.sender, &record.target].map(|session| state.hub.work_owner(session));
    if owners == [WorkOwner::Hub; 2] || store.watches_have_moved().await? {
        return store.admit_peer_watch(record, mode).await;
    }
    let work = work(record);
    match owners {
        [WorkOwner::Nobody, _] => return Ok(PeerWatchAdmission::SenderUnavailable),
        [_, WorkOwner::Nobody] => return Ok(PeerWatchAdmission::TargetUnavailable),
        _ if is_given_up(state, record) => return Ok(PeerWatchAdmission::SenderUnavailable),
        _ => {}
    }
    let leased = Leased {
        sender: owners[0] == WorkOwner::Actor,
        target: owners[1] == WorkOwner::Actor,
    };
    let mut holders = Vec::new();
    if leased.sender {
        holders.push((record.sender.as_str(), Role::Owner));
    }
    if leased.target {
        holders.push((record.target.as_str(), Role::Participant));
    }
    let about = About::new(&state.peer_watches.leased, &work);
    let deadline = now_ms().saturating_add(LEASE_MS);
    let desk = desk(state);
    let admitted = admit_with(&desk, &work, &holders, deadline, async |_| {
        let outcome = store.admit_leased_peer_watch(record, mode, leased).await?;
        Ok(match outcome {
            PeerWatchAdmission::Admitted => Recorded::Yes(outcome),
            _ => Recorded::No(outcome),
        })
    });
    let outcome = match admitted.await? {
        Admitted::Ready(outcome) | Admitted::NotRecorded(outcome) => outcome,
        Admitted::Refused { holder, .. } if holders[holder].1 == Role::Owner => {
            PeerWatchAdmission::SenderUnavailable
        }
        Admitted::Refused { .. } => PeerWatchAdmission::TargetUnavailable,
        Admitted::TooLate(_) => {
            store.delete_peer_watch(record).await?;
            PeerWatchAdmission::SenderUnavailable
        }
    };
    drop(about);
    Ok(outcome)
}

/// Give an unsettled watch to `successor`, which has an actor.
pub(super) async fn hand_over(
    state: &AppState,
    store: &Store,
    record: &PeerWatch,
    successor: &str,
) -> anyhow::Result<PeerWatchRetarget> {
    let PeerWatch {
        target,
        prompt,
        generation,
        ..
    } = record;
    // It has a lease for this watch already.
    let same = store.peer_watch_exists(successor, target, prompt, generation);
    if same.await? {
        return store
            .retarget_leased_peer_watch(record, successor, true)
            .await;
    }
    let work = work(record);
    let _about = About::new(&state.peer_watches.leased, &work);
    let holders = [(successor, Role::Owner)];
    let deadline = now_ms().saturating_add(LEASE_MS);
    let desk = desk(state);
    let moved = admit_with(&desk, &work, &holders, deadline, async |_| {
        let moved = store.retarget_leased_peer_watch(record, successor, true);
        Ok(match moved.await? {
            moved @ PeerWatchRetarget::Moved { .. } => Recorded::Yes(moved),
            other => Recorded::No(other),
        })
    });
    Ok(match moved.await? {
        // Too late for the lease, but the watch is there, and goes on.
        Admitted::Ready(moved) | Admitted::NotRecorded(moved) | Admitted::TooLate(moved) => moved,
        Admitted::Refused { .. } => PeerWatchRetarget::Unavailable,
    })
}

/// The notice for a sender with an actor, and the end of its watches, in one commit.
/// The session is told by [`follow`].
pub(super) async fn record(store: &Store, spec: &durable::Spec<'_>) -> anyhow::Result<()> {
    if store.peer_notice(spec.sender, spec.cmid).await?.is_none() {
        let notice = NewPeerNotice {
            completion_id: spec.cmid.to_owned(),
            parent_session_id: spec.sender.to_owned(),
            notice_kind: spec.kind,
            membership_available: spec.kind != PeerNoticeKind::SignalDigest,
            member_keys: spec.member_keys.clone(),
            startup_failure_json: spec.startup_failure_json.clone(),
            // The session counts its own clears.
            clear_generation: 0,
            notice_text: spec.text.to_owned(),
            now_ms: now_ms(),
        };
        store
            .record_told_peer_notice(&notice, &spec.watches)
            .await?;
    }
    durable::retire_watches(store, &spec.watches).await
}

/// Take back what was said about an idle target. False: the agent has it, or gets it.
pub(super) async fn take_back(
    desk: &Sessions,
    store: &Store,
    session: &str,
    notice: &str,
    because: (NoticeDeliveryState, &str),
) -> anyhow::Result<bool> {
    untell(desk, store, session, notice, because, now_ms()).await
}

/// Bring a session with an actor up to date with its rows: first its notices, then the
/// leases of its watches.
///
/// # Errors
/// When a side does not answer. Then it is tried again.
async fn follow(state: &AppState, session: &str) -> anyhow::Result<()> {
    let store = state.store.as_ref().context("there is no Store")?;
    if state.hub.work_owner(session) != WorkOwner::Actor || store.watches_have_moved().await? {
        return Ok(());
    }
    let Some(actors) = state.session_maintenance.commands.actors() else {
        return Ok(());
    };
    let (desk, leases) = (desk(state), &state.peer_watches.leased);
    let stored = async || flush_prompt_evidence(&state.hub, session).await;
    for (of, id, text) in store.open_peer_notices().await? {
        if of != session {
            continue;
        }
        // A notice may be that of many watches or of none, so it ends no lease.
        let nothing = Work {
            kind: WorkKind::Watch,
            id: id.clone(),
        };
        let row = Row::Over {
            clean: true,
            notice: Some(Waiting {
                id,
                text,
                source: NoticeSource::SessionNotice,
                clear_generation: None,
            }),
        };
        let of = (session, &nothing);
        leases
            .follower
            .follow(&desk, store, of, row, stored)
            .await?;
    }
    let mut open = actors.open_leases(WorkKind::Watch)?;
    open.retain(|lease| lease.session == session && !leases.about.lock().contains(&lease.work));
    if open.is_empty() {
        return Ok(());
    }
    // Read after the look at `about`, so a watch that was just recorded is there.
    let rows = store.watches_in_main().await?.unwrap_or_default();
    let named = |row: &&PeerWatch| row.sender == session || row.target == session;
    let rows: HashSet<_> = rows.iter().filter(named).map(|row| work(row).id).collect();
    for lease in open {
        let row = if rows.contains(&lease.work) {
            Row::Open
        } else {
            Row::Missing
        };
        let work = Work {
            kind: WorkKind::Watch,
            id: lease.work,
        };
        let of = (session, &work);
        leases
            .follower
            .follow(&desk, store, of, row, stored)
            .await?;
    }
    Ok(())
}

/// [`follow`] for the sessions of a watch that has changed. An error is only logged,
/// because the next round does the rest.
pub(super) async fn changed(state: &AppState, sessions: &[&str]) {
    for session in sessions {
        if let Err(error) = follow(state, session).await {
            let error = format!("{error:#}");
            tracing::warn!(session, error, "a session is told of its watches later");
        }
    }
}

/// All leases of watches, and all peer notices that wait.
pub(in crate::server) async fn follow_all(state: &AppState) {
    relay::go_on(state).await;
    let sessions = async {
        let store = state.store.as_ref().context("there is no Store")?;
        let Some(actors) = state.session_maintenance.commands.actors() else {
            return Ok(BTreeSet::new());
        };
        let leases = actors.open_leases(WorkKind::Watch)?.into_iter();
        let mut sessions: BTreeSet<_> = leases.map(|lease| lease.session).collect();
        let notices = store.open_peer_notices().await?;
        sessions.extend(notices.into_iter().map(|(session, ..)| session));
        anyhow::Ok(sessions)
    };
    match sessions.await {
        Ok(sessions) => {
            for session in &sessions {
                changed(state, &[session]).await;
            }
        }
        Err(error) => {
            let error = format!("{error:#}");
            tracing::warn!(error, "the watches of sessions with actors wait");
        }
    }
}

/// [`follow_all`] at a start and with every round.
pub(super) async fn run(state: &AppState) {
    let mut shutdown = state.shutdown.clone();
    while !*shutdown.borrow() {
        follow_all(state).await;
        tokio::select! {
            () = tokio::time::sleep(ROUND) => {}
            _ = shutdown.wait_for(|stopping| *stopping) => {}
        }
    }
}

/// Somebody deletes the session for good. It waits for nobody any more. Whoever waits
/// for it goes on, and hears that it is gone when it is: the deletion may still be
/// refused. Repeating it does the rest.
pub(in crate::server) async fn give_up(state: &AppState, session: &str) -> anyhow::Result<()> {
    if state.hub.work_owner(session) != WorkOwner::Actor {
        return Ok(());
    }
    let store = state.store.as_ref().context("there is no Store")?;
    for record in store.watches_in_main().await?.unwrap_or_default() {
        if record.sender == session {
            let given_up = &state.peer_watches.leased.given_up;
            given_up.lock().insert(work(&record).id);
            store.delete_peer_watch(&record).await?;
            changed(state, &[&record.target]).await;
        } else if record.target == session {
            // Such a lease would keep the session here for as long as the other waits.
            end(&desk(state), &work(&record), &[session]).await?;
        }
    }
    relay::finish(state, store, session).await?;
    follow(state, session).await
}

#[cfg(test)]
pub(in crate::server) mod tests;
