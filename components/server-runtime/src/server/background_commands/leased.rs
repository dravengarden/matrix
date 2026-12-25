//! Commands of sessions that have an actor. Their rows stay in the main Store. The
//! session grants a lease before the row is there, keeps it before anything starts,
//! and queues the notice itself. [`follow_all`] repeats whatever a crash broke off.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, ensure};

use super::{AppState, now_ms, rules, stop_for_session_delete};
use crate::{
    core::WorkOwner,
    matrix_session_rules::work::{NoticeSource, Refusal, Role, Work, WorkKind},
    server::{
        managed_calls::leased as leased_calls,
        managed_calls::moved_session::{
            Admitted, Recorded, admit as admit_with,
            follow::{Row, Waiting},
            untell,
        },
        work_commands::{LEASE_MS, Sessions, unavailable},
    },
    store::{
        NoticeDeliveryState, Store,
        background_commands::{
            AdmitBackgroundCommand, AdmitBackgroundCommandOutcome as Outcome,
            BackgroundCleanupState, BackgroundCommandRecord as Record,
            completion_id_for_bg_command,
        },
        session_fence::{HAS_MOVED, NOBODY_HAS_IT},
    },
};

/// For everything that the Hub has sent to the Store.
const PATIENCE: Duration = Duration::from_secs(10);

#[cfg(test)]
pub(in crate::server) mod tests;

fn work(command: &str) -> Work {
    Work {
        kind: WorkKind::Command,
        id: command.to_owned(),
    }
}

fn desk(state: &AppState) -> Sessions {
    Sessions(Arc::clone(&state.session_maintenance.commands))
}

/// Record a new command that its session has agreed to. Admitted: it may start, and
/// the caller ends its mark as one that is about to.
pub(super) async fn admit(
    state: &Arc<AppState>,
    store: &Store,
    new: AdmitBackgroundCommand,
) -> Result<Outcome> {
    let (id, session) = (new.command_id.clone(), new.session_id.clone());
    let known = store.background_command_by_operation(&session, &new.operation_id);
    if known.await?.is_some() {
        return store.admit_background_command(new).await;
    }
    state.background_commands.mark_inflight(&id);
    let outcome = begin(state, store, new).await;
    if !matches!(outcome, Ok(Outcome::Admitted(_))) {
        state.background_commands.clear_inflight(&id);
        follow_soon(state, &session, &id);
    }
    outcome
}

/// Nobody has the session, so only a command that is there already is an answer. The
/// fence alone does not do: while every session is held, its mark can be missing.
pub(super) async fn known(store: &Store, new: AdmitBackgroundCommand) -> Result<Outcome> {
    let known = store.background_command_by_operation(&new.session_id, &new.operation_id);
    if known.await?.is_some() {
        return store.admit_background_command(new).await;
    }
    Ok(Outcome::Refused {
        code: HAS_MOVED,
        message: NOBODY_HAS_IT.to_owned(),
    })
}

async fn begin(state: &AppState, store: &Store, new: AdmitBackgroundCommand) -> Result<Outcome> {
    let (work, session) = (work(&new.command_id), new.session_id.clone());
    let mut recorded = None;
    let (desk, holders) = (desk(state), [(session.as_str(), Role::Owner)]);
    let deadline = now_ms().saturating_add(LEASE_MS);
    let admitted = admit_with(&desk, &work, &holders, deadline, async |grants| {
        let clear_generation = i64::try_from(grants[0].clear_generation)?;
        let outcome = store.admit_leased_background_command(new, clear_generation);
        Ok(match outcome.await? {
            Outcome::Admitted(record) => {
                recorded = Some(record.clone());
                Recorded::Yes(Outcome::Admitted(record))
            }
            other => Recorded::No(other),
        })
    });
    let admitted = admitted.await;
    if let Some(record) = &recorded
        && !matches!(admitted, Ok(Admitted::Ready(_)))
    {
        never_started(store, record).await?;
    }
    Ok(match admitted? {
        Admitted::Ready(outcome) | Admitted::NotRecorded(outcome) => outcome,
        Admitted::Refused { reason, .. } => unavailable(reason),
        Admitted::TooLate(_) => unavailable(Refusal::Closing),
    })
}

/// The caller hears of it now, so nobody else has to. If this fails, the next question
/// to the Machine ends the command, and the session is told.
async fn never_started(store: &Store, record: &Record) -> Result<()> {
    let message = "the session gave the command up before it started";
    let end = rules::refused(record, "session_unavailable", message, false, now_ms());
    store.settle_background_command(end).await.map(drop)
}

/// All output of the session that the Controller has is in the Store.
pub(in crate::server) async fn stored(state: &AppState, session: &str) -> Result<()> {
    if !state.hub.has_store_writer() {
        return Ok(());
    }
    let stored = state.hub.store_barrier_for(&[session]);
    let stored = stored.context("the Store takes nothing")?;
    let stored = tokio::time::timeout(PATIENCE, stored).await??;
    let all = stored.map_err(anyhow::Error::msg)?;
    ensure!(all, "nobody knows what is stored");
    Ok(())
}

/// The commands and their notices are still in the main Store.
async fn has_rows(store: &Store) -> Result<bool> {
    Ok(!store.background_commands_have_moved().await? && !store.notices_tell_themselves().await?)
}

/// Bring the session of a command up to date with its rows.
///
/// # Errors
/// When a side does not answer. Then it is tried again.
pub(super) async fn follow(state: &AppState, session: &str, command: &str) -> Result<()> {
    let store = state.store.as_ref().context("there is no Store")?;
    // One that is about to be recorded has a lease and no row.
    if state.hub.work_owner(session) != WorkOwner::Actor
        || state.background_commands.is_inflight(command)
        || !has_rows(store).await?
    {
        return Ok(());
    }
    let row = match store.background_command(session, command).await? {
        None => Row::Missing,
        Some(record) if !record.state.is_terminal() => Row::Open,
        Some(record) => {
            let id = completion_id_for_bg_command(command);
            let notice = store.background_command_notice(session, &id).await?;
            let open = |state| {
                matches!(
                    state,
                    NoticeDeliveryState::Enqueued | NoticeDeliveryState::Accepted
                )
            };
            Row::Over {
                clean: record.cleanup_state == BackgroundCleanupState::Confirmed,
                notice: notice
                    .filter(|notice| open(notice.state))
                    .map(|notice| Waiting {
                        id: notice.completion_id,
                        text: notice.notice_text,
                        source: NoticeSource::BackgroundCommand,
                        clear_generation: u64::try_from(notice.clear_generation).ok(),
                    }),
            }
        }
    };
    let stored = async || stored(state, session).await;
    let follower = &state.background_commands.follower;
    let of = (session, &work(command));
    follower.follow(&desk(state), store, of, row, stored).await
}

/// [`follow`], without a caller that waits for the session.
pub(super) fn follow_soon(state: &Arc<AppState>, session: &str, command: &str) {
    if state.hub.work_owner(session) != WorkOwner::Actor {
        return;
    }
    let state = Arc::clone(state);
    let (session, command) = (session.to_owned(), command.to_owned());
    tokio::spawn(async move {
        if let Err(error) = follow(&state, &session, &command).await {
            let error = format!("{error:#}");
            tracing::warn!(
                session,
                command,
                error,
                "a session is told of a command later"
            );
        }
    });
}

/// All leases of commands, and all notices of commands that wait.
pub(in crate::server) async fn follow_all(state: &AppState) {
    if let Err(error) = try_follow_all(state).await {
        let error = format!("{error:#}");
        tracing::warn!(error, "the commands of sessions with actors wait");
    }
}

async fn try_follow_all(state: &AppState) -> Result<()> {
    let store = state.store.as_ref().context("there is no Store")?;
    let Some(actors) = state.session_maintenance.commands.actors() else {
        return Ok(());
    };
    if !has_rows(store).await? {
        return Ok(());
    }
    let leases = actors.open_leases(WorkKind::Command)?;
    // The oldest notice comes first, so that the agent hears of the ends in order.
    let mut all = store.open_background_command_notices().await?;
    all.extend(leases.into_iter().map(|lease| (lease.session, lease.work)));
    let mut seen = BTreeSet::new();
    all.retain(|one| seen.insert(one.clone()));
    for (session, command) in all {
        if let Err(error) = follow(state, &session, &command).await {
            let error = format!("{error:#}");
            tracing::warn!(
                session,
                command,
                error,
                "a session is told of a command later"
            );
        }
    }
    Ok(())
}

/// The agent has read the result. A notice that is on its way arrives all the same.
pub(super) async fn withdraw(state: &Arc<AppState>, session: &str, command: &str, reason: &str) {
    let taken_back = async {
        let store = state.store.as_ref().context("there is no Store")?;
        let id = completion_id_for_bg_command(command);
        let notice = store.background_command_notice(session, &id).await?;
        if notice.is_some_and(|notice| notice.state == NoticeDeliveryState::Enqueued) {
            let read = (NoticeDeliveryState::Consumed, reason);
            untell(&desk(state), store, session, &id, read, now_ms()).await?;
        }
        anyhow::Ok(())
    };
    if let Err(error) = taken_back.await {
        let error = format!("{error:#}");
        tracing::warn!(session, command, error, "a notice is not taken back");
    }
    follow_soon(state, session, command);
}

/// Somebody deletes the session for good, so its commands and calls stop, no approval
/// starts one any more, and nobody reads what is still for it. Repeating it does the rest.
pub(in crate::server) async fn give_up(state: &Arc<AppState>, session: &str) -> Result<()> {
    if state.hub.work_owner(session) != WorkOwner::Actor {
        return Ok(());
    }
    let store = state.store.as_ref().context("there is no Store")?;
    let control = &state.machine_control;
    stop_for_session_delete(Some(store), control, &state.background_commands, session).await;
    leased_calls::cancel_all(state, session).await?;
    for notice in store.waiting_notices(session).await? {
        let deleted = (NoticeDeliveryState::Consumed, "session_deleted");
        untell(&desk(state), store, session, &notice, deleted, now_ms()).await?;
    }
    follow_all(state).await;
    leased_calls::follow_all(state).await;
    Ok(())
}
