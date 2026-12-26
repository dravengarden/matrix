//! Calls with an end that a session actor has. Their rows stay in the main Store. Each
//! such end grants a lease before the row is there and keeps it before anything
//! starts, and the parent queues the notices itself. [`follow_all`] repeats whatever a
//! crash broke off.
use std::{collections::BTreeSet, sync::Arc};

use anyhow::{Context as _, Result, bail};

use super::{
    AppState, approval,
    coordinator::{cancel_call, error},
    moved_session::{
        Admitted, Recorded, admit as admit_with,
        follow::{Row, Waiting},
        keep, untell,
    },
    wait_observation::wants_notice,
};
use crate::{
    core::WorkOwner,
    managed_calls::{Conversation, Request, lifecycle::Record, notice::call_notice},
    matrix_session_rules::work::{NoticeSource, Refusal, Role, Work, WorkKind},
    server::{
        background_commands::leased::stored,
        work_commands::{LEASE_MS, Sessions},
    },
    store::{
        ApprovalNoticeRecord, NoticeDeliveryState, Store, completion_id_for_call,
        managed_calls::Leased,
    },
};

#[cfg(test)]
pub(in crate::server) mod tests;

/// Why a call is not recorded now. A later attempt may do.
pub const WAITS: &str = "a session of the call is busy with another operation";
const TRASHED: &str = "parent session is in Trash";
const NO_CHILD: &str = "managed child unavailable or incompatible";
/// Notices of the Store in one read.
const PAGE: i64 = 128;

tokio::task_local! {
    /// The approval whose launch this task is.
    pub static LAUNCH: String;
}

fn work(call: &str) -> Work {
    Work {
        kind: WorkKind::Call,
        id: call.to_owned(),
    }
}

fn desk(state: &AppState) -> Sessions {
    Sessions(Arc::clone(&state.session_maintenance.commands))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

const fn is_open(state: NoticeDeliveryState) -> bool {
    matches!(
        state,
        NoticeDeliveryState::Enqueued | NoticeDeliveryState::Accepted
    )
}

/// The ends of a call that an actor has: they grant a lease.
///
/// # Errors
/// When nobody has one of them now.
fn holders<'a>(
    state: &AppState,
    parent: &'a str,
    child: Option<&'a str>,
) -> Result<Vec<(&'a str, Role)>> {
    let mut holders = Vec::with_capacity(2);
    let ends = [(Some(parent), Role::Owner), (child, Role::Participant)];
    for (session, role) in ends {
        let Some(session) = session else { continue };
        match state.hub.work_owner(session) {
            WorkOwner::Hub => {}
            WorkOwner::Actor => holders.push((session, role)),
            WorkOwner::Nobody => bail!(WAITS),
        }
    }
    Ok(holders)
}

/// A call that is about to be recorded has a lease and no row.
struct Admitting<'a>(&'a AppState, &'a str);

impl<'a> Admitting<'a> {
    fn begin(state: &'a AppState, call: &'a str) -> Self {
        let calls = &state.managed_calls.admitting;
        calls.lock().insert(call.to_owned());
        Self(state, call)
    }
}

impl Drop for Admitting<'_> {
    fn drop(&mut self) {
        self.0.managed_calls.admitting.lock().remove(self.1);
    }
}

fn continued(request: &Request) -> Option<&str> {
    match &request.conversation {
        Conversation::Continue { child_session_id } => Some(child_session_id),
        // It does not exist yet.
        Conversation::Fresh {} => None,
    }
}

/// Deferred launches need the same transactional approval check even
/// when both ends still belong to the Hub.
pub(super) fn concerns(state: &AppState, parent: &str, request: &Request) -> bool {
    let owner = |session| state.hub.work_owner(session);
    let child = continued(request).map_or(WorkOwner::Hub, owner);
    LAUNCH.try_with(|_| ()).is_ok() || owner(parent) != WorkOwner::Hub || child != WorkOwner::Hub
}

/// Record a new call that its sessions have agreed to. `None`: the Hub has all of
/// them, or the calls are in the ledger and nobody was asked, so the ordinary way records it.
///
/// # Errors
/// Nothing is recorded, or nobody knows. The request ID tells it later.
pub(super) async fn admit(
    state: &Arc<AppState>,
    new: &Record,
    request: &Request,
    owner_turn: Option<i64>,
) -> Result<Option<Record>> {
    let store = state.store.as_ref().context("there is no Store")?;
    if store.calls_tell_themselves().await? {
        // The ordinary way does not know that a person was asked.
        let Ok(approval) = LAUNCH.try_with(String::clone) else {
            return Ok(None);
        };
        let launched = store.admit_launched_managed_call(new, request, owner_turn, &approval);
        return launched.await.map(Some);
    }
    let parent = new.placement.parent_session_id.as_str();
    let holders = holders(state, parent, continued(request))?;
    if holders.is_empty() {
        if let Ok(approval) = LAUNCH.try_with(String::clone) {
            let guard = Leased {
                approval: Some(&approval),
                ..Leased::default()
            };
            return store
                .admit_leased_managed_call(new, request, owner_turn, guard)
                .await
                .map(Some);
        }
        return Ok(None);
    }
    let admitting = Admitting::begin(state, &new.call_id);
    let admitted = lease_and_record(state, store, new, request, owner_turn, &holders).await;
    drop(admitting);
    if !matches!(&admitted, Ok(record) if record.call_id == new.call_id) {
        for (session, _) in holders {
            follow_soon(state, session, &new.call_id);
        }
    }
    admitted.map(Some)
}

async fn lease_and_record(
    state: &AppState,
    store: &Store,
    new: &Record,
    request: &Request,
    owner_turn: Option<i64>,
    holders: &[(&str, Role)],
) -> Result<Record> {
    let has = |role| holders.iter().any(|(_, holder)| *holder == role);
    let launch = LAUNCH.try_with(String::clone).ok();
    let leased = Leased {
        parent: has(Role::Owner),
        child: has(Role::Participant),
        approval: launch.as_deref(),
    };
    let mut recorded = None;
    let (desk, work) = (desk(state), work(&new.call_id));
    let deadline = now_ms().saturating_add(LEASE_MS);
    let mut asked = false;
    let admitted = admit_with(&desk, &work, holders, deadline, async |_| {
        asked = true;
        let record = store.admit_leased_managed_call(new, request, owner_turn, leased);
        let record = record.await?;
        Ok(if record.call_id == new.call_id {
            recorded = Some(record.clone());
            Recorded::Yes(record)
        } else {
            Recorded::No(record)
        })
    });
    match admitted.await {
        // The runner asks once more before it starts the call, and ends it if a
        // session has given it up.
        Ok(Admitted::Ready(record) | Admitted::NotRecorded(record) | Admitted::TooLate(record)) => {
            Ok(record)
        }
        Ok(Admitted::Refused { holder, reason }) => Err(anyhow::anyhow!(match reason {
            Refusal::Full | Refusal::Reserved => WAITS,
            _ if holders[holder].1 == Role::Owner => TRASHED,
            _ => NO_CHILD,
        })),
        Err(error) if !asked => Err(error.context(WAITS)),
        Err(error) => recorded.ok_or(error),
    }
}

/// Whether the sessions of a queued call still agree. A no is for good.
///
/// # Errors
/// Nobody knows now, so the call waits.
pub(in crate::server) async fn may_start(
    state: &AppState,
    store: &Store,
    call: &Record,
) -> Result<bool> {
    if store.calls_tell_themselves().await? {
        return store.managed_call_may_start(call).await;
    }
    let child = call.child_session_id.as_str();
    let parent = call.placement.parent_session_id.as_str();
    let holders = holders(state, parent, Some(child))?;
    let sessions: Vec<&str> = holders.iter().map(|(session, _)| *session).collect();
    if sessions.is_empty() {
        return Ok(true);
    }
    keep(&desk(state), &work(&call.call_id), &sessions).await
}

/// Nobody has an end of the call now, so nothing of it starts.
pub(super) fn waits(state: &AppState, call: &Record) -> bool {
    let ends = [&call.placement.parent_session_id, &call.child_session_id];
    let owner = |session: &String| state.hub.work_owner(session);
    ends.into_iter()
        .any(|session| owner(session) == WorkOwner::Nobody)
}

/// Bring a session up to date with the row of one of its calls.
///
/// # Errors
/// When a side does not answer. Then it is tried again.
pub(super) async fn follow(state: &AppState, session: &str, call: &str) -> Result<()> {
    let store = state.store.as_ref().context("there is no Store")?;
    if state.hub.work_owner(session) != WorkOwner::Actor
        || state.managed_calls.admitting.lock().contains(call)
        || store.calls_tell_themselves().await?
        || store.notices_tell_themselves().await?
    {
        return Ok(());
    }
    let row = match store.managed_call_of(session, call).await? {
        None => Row::Missing,
        Some(record) if !record.state.terminal() => Row::Open,
        Some(record) => Row::Over {
            clean: true,
            notice: if record.placement.parent_session_id == session && wants_notice(&record) {
                let notice = store.call_notice_delivery(session, call).await?;
                notice
                    .filter(|notice| is_open(notice.state))
                    .map(|notice| Waiting {
                        id: notice.completion_id,
                        text: call_notice(&record),
                        source: NoticeSource::ManagedCall,
                        // A Clear ends the row.
                        clear_generation: None,
                    })
            } else {
                None
            },
        },
    };
    let (follower, work) = (&state.managed_calls.follower, work(call));
    let stored = async || stored(state, session).await;
    let of = (session, &work);
    follower.follow(&desk(state), store, of, row, stored).await
}

fn later(session: &str, work: &str, told: Result<()>) {
    if let Err(error) = told {
        let error = format!("{error:#}");
        tracing::warn!(session, work, error, "a session is told of a call later");
    }
}

/// [`follow`], without a caller that waits for the session.
pub(super) fn follow_soon(state: &Arc<AppState>, session: &str, call: &str) {
    if state.hub.work_owner(session) != WorkOwner::Actor {
        return;
    }
    let state = Arc::clone(state);
    let (session, call) = (session.to_owned(), call.to_owned());
    tokio::spawn(async move {
        later(&session, &call, follow(&state, &session, &call).await);
    });
}

/// The call is over. Its ends that an actor has hear of it.
pub(super) fn ended(state: &Arc<AppState>, call: &Record) {
    for session in [&call.placement.parent_session_id, &call.child_session_id] {
        follow_soon(state, session, &call.call_id);
    }
}

/// Its session is deleted for good, so no approval can start a call any more, and the
/// calls that it began stop. A call whose approval was faster has its lease already.
///
/// # Errors
/// When the approvals cannot be taken back, or the leases cannot be read.
pub(in crate::server) async fn cancel_all(state: &Arc<AppState>, parent: &str) -> Result<()> {
    let actors = state.session_maintenance.commands.actors();
    let actors = actors.context("no session belongs to an actor")?;
    let store = state.store.as_ref().context("there is no Store")?;
    approval::withdraw_all(state, store, parent).await?;
    for lease in actors.open_leases(WorkKind::Call)? {
        if lease.session == parent {
            // A call of another parent, which this session answers, goes on.
            cancel_call(state, parent, &lease.work).await;
        }
    }
    Ok(())
}

/// What a person said about a call that the parent asked for. An approval has no lease.
///
/// # Errors
/// When a side does not answer. Then it is tried again.
pub(super) async fn tell_outcome(state: &AppState, outcome: &ApprovalNoticeRecord) -> Result<()> {
    let store = state.store.as_ref().context("there is no Store")?;
    let notice = &outcome.ledger;
    let session = notice.parent_session_id.as_str();
    if state.hub.work_owner(session) != WorkOwner::Actor || !is_open(notice.state) {
        return Ok(());
    }
    let waiting = Waiting {
        id: notice.completion_id.clone(),
        text: notice.notice_text.clone(),
        source: NoticeSource::ApprovalNotice,
        clear_generation: u64::try_from(notice.clear_generation).ok(),
    };
    let stored = async || stored(state, session).await;
    let (follower, desk) = (&state.managed_calls.follower, desk(state));
    let told = follower.tell(&desk, store, session, waiting, None, stored);
    told.await.map(drop)
}

/// [`tell_outcome`] for all that wait, without a caller that waits for the session.
pub(super) fn outcomes_soon(state: &Arc<AppState>, session: &str) {
    if state.hub.work_owner(session) != WorkOwner::Actor {
        return;
    }
    let state = Arc::clone(state);
    tokio::spawn(async move { follow_all(&state).await });
}

/// All leases of calls, and all notices of calls and approvals that wait. The oldest
/// notice comes first, so that the agent hears of the ends in order.
pub(in crate::server) async fn follow_all(state: &AppState) {
    if let Err(error) = try_follow_all(state).await {
        let error = format!("{error:#}");
        tracing::warn!(error, "the calls of sessions with actors wait");
    }
}

enum Told {
    Call(String, String),
    Outcome(Box<ApprovalNoticeRecord>),
}

async fn try_follow_all(state: &AppState) -> Result<()> {
    let store = state.store.as_ref().context("there is no Store")?;
    let Some(actors) = state.session_maintenance.commands.actors() else {
        return Ok(());
    };
    if store.notices_tell_themselves().await? {
        return Ok(());
    }
    let mut all = Vec::new();
    let mut after: Option<(i64, String)> = None;
    loop {
        let from = after.as_ref().map(|(at_ms, id)| (*at_ms, id.as_str()));
        let page = store.unsettled_call_notices_page(from, PAGE).await?;
        after = page
            .last()
            .map(|last| (last.created_at_ms, last.completion_id.clone()));
        let full = i64::try_from(page.len())? == PAGE;
        all.extend(
            page.into_iter()
                .filter(|one| is_open(one.state))
                .map(|one| {
                    let told = Told::Call(one.parent_session_id, one.call_id);
                    (one.created_at_ms, told)
                }),
        );
        if !full {
            break;
        }
    }
    after = None;
    loop {
        let from = after.as_ref().map(|(at_ms, id)| (*at_ms, id.as_str()));
        let page = store.unsettled_approval_notices_page(from, PAGE).await?;
        after = page
            .last()
            .map(|last| (last.ledger.created_at_ms, last.ledger.completion_id.clone()));
        let full = i64::try_from(page.len())? == PAGE;
        all.extend(page.into_iter().map(|one| {
            let at_ms = one.ledger.created_at_ms;
            (at_ms, Told::Outcome(Box::new(one)))
        }));
        if !full {
            break;
        }
    }
    all.sort_by_key(|(at_ms, _)| *at_ms);
    let leases = actors.open_leases(WorkKind::Call)?.into_iter();
    all.extend(leases.map(|lease| (0, Told::Call(lease.session, lease.work))));
    let mut seen = BTreeSet::new();
    for (_, told) in all {
        match told {
            Told::Call(session, call) => {
                if seen.insert((session.clone(), call.clone())) {
                    later(&session, &call, follow(state, &session, &call).await);
                }
            }
            Told::Outcome(outcome) => {
                let told = tell_outcome(state, &outcome).await;
                let session = &outcome.ledger.parent_session_id;
                later(session, &outcome.approval_id, told);
            }
        }
    }
    Ok(())
}

/// The agent has read the result. A notice that is on its way arrives all the same.
pub(super) async fn result_read(state: &AppState, session: &str, call: &str) {
    if state.hub.work_owner(session) != WorkOwner::Actor {
        return;
    }
    let taken_back = async {
        let store = state.store.as_ref().context("there is no Store")?;
        let notice = store.call_notice_delivery(session, call).await?;
        if notice.is_some_and(|notice| notice.state == NoticeDeliveryState::Enqueued) {
            let read = (NoticeDeliveryState::Consumed, "result_read");
            let id = completion_id_for_call(call);
            untell(&desk(state), store, session, &id, read, now_ms()).await?;
        }
        anyhow::Ok(())
    };
    if let Err(error) = taken_back.await {
        let error = format!("{error:#}");
        tracing::warn!(session, call, error, "a notice is not taken back");
    }
}

/// [`WAITS`] as the answer to a request.
pub(super) fn busy() -> serde_json::Value {
    let mut value = error("capacity", "not_submitted");
    value["error"]["retryable"] = true.into();
    value["error"]["reason"] = "session_busy".into();
    value
}
