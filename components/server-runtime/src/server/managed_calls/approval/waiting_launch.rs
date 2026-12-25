//! Approved calls of sessions with actors that could not be admitted yet. The row
//! keeps them; this shows them, so that a person can take one back. Trying again shows
//! it again, also after a restart.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::ensure;
use serde_json::{Value, json};

use super::durable::{Decided, now_ms};
use super::{Approvals, Decision, MAX_SHOWN, launch};
use crate::core::{Event, WorkOwner};
use crate::server::AppState;
use crate::store::{
    ApprovalNoticeInput, ApprovalNoticeOutcome, DeferredSettlement, ManagedCallApproval, Store,
};

/// The sweep tries again every 30 seconds.
const SHOWN: Duration = Duration::from_secs(75);

/// How long a deletion waits for its notice.
const STORED: Duration = Duration::from_secs(10);

/// True while the deletion runs, and after one that did not finish.
pub(in crate::server) const DELETION_TITLE: &str = "Permanent deletion started";
const DELETION_DETAIL: &str = "Calls that waited for your approval were taken back. If you \
    still see this session, its deletion did not finish. Delete it again, or go on: the \
    agent has to ask again for a call that it still needs.";

struct Launch {
    row: ManagedCallApproval,
    seen: Instant,
}

/// By parent, then by approval.
#[derive(Default)]
pub(super) struct Launches(parking_lot::Mutex<BTreeMap<String, BTreeMap<String, Launch>>>);

impl Launches {
    fn note(&self, row: &ManagedCallApproval) {
        let mut parents = self.0.lock();
        let of = parents.entry(row.parent_session_id.clone()).or_default();
        let (row, seen) = (row.clone(), Instant::now());
        of.insert(row.approval_id.clone(), Launch { row, seen });
    }

    /// Whether it was shown.
    pub(super) fn forget(&self, parent: &str, approval: &str) -> bool {
        let mut parents = self.0.lock();
        let Some(of) = parents.get_mut(parent) else {
            return false;
        };
        let shown = of.remove(approval).is_some();
        if of.is_empty() {
            parents.remove(parent);
        }
        shown
    }

    pub(super) fn parents(&self) -> Vec<String> {
        self.0.lock().keys().cloned().collect()
    }

    fn presented(&self, parent: &str, presented: &[String]) -> Vec<String> {
        let parents = self.0.lock();
        let of = parents.get(parent);
        of.map_or_else(Vec::new, |of| {
            let shown = of.keys().filter(|id| presented.contains(id));
            shown.cloned().collect()
        })
    }

    fn view(&self, parent: &str, caller: &str) -> Option<Value> {
        let parents = self.0.lock();
        let of = parents.get(parent)?;
        let left = |launch: &Launch| SHOWN.saturating_sub(launch.seen.elapsed()).as_millis();
        let ttl_ms = u64::try_from(of.values().map(left).max()?).ok()?;
        if ttl_ms == 0 {
            return None;
        }
        let agents: std::collections::BTreeSet<&str> = of
            .values()
            .map(|launch| launch.row.agent.as_str())
            .collect();
        let item = |launch: &Launch| {
            let row = &launch.row;
            let purpose: Value = serde_json::from_str(&row.purpose_json).unwrap_or(Value::Null);
            let mut item = json!({
                "approval_request_id": row.approval_id,
                "agent": row.agent,
                "purpose": purpose,
                "summary": row.summary,
            });
            if let Some(preset) = &row.preset {
                item["preset"] = json!(preset);
            }
            item
        };
        Some(json!({
            "schema": 1,
            "caller": caller,
            "reason": "launch_waiting",
            "requests": of.len(),
            "agents": agents,
            "items": of.values().take(MAX_SHOWN).map(item).collect::<Vec<_>>(),
            "request_ids": of.keys().collect::<Vec<_>>(),
            "prompt_revision": 0,
            "ttl_ms": ttl_ms,
        }))
    }
}

impl Approvals {
    /// What a person sees: the questions, and without one the launches that wait.
    pub fn shown(&self, parent: &str, caller: &str) -> Option<Value> {
        let questions = self.view(parent, caller);
        questions.or_else(|| self.launches.view(parent, caller))
    }
}

pub(super) fn show(state: &AppState, parent: &str) {
    if let Some(info) = state.hub.session_info(parent) {
        let approvals = &state.managed_calls.approvals;
        let shown = approvals.shown(parent, &info.meta.provider);
        state.hub.broadcast_call_approval(parent, shown);
    }
}

/// The launch comes again. A session of the Hub waits as before.
pub(super) fn waits(state: &AppState, row: &ManagedCallApproval) {
    let parent = &row.parent_session_id;
    if state.hub.work_owner(parent) == WorkOwner::Hub {
        return;
    }
    state.managed_calls.approvals.launches.note(row);
    show(state, parent);
}

fn cancelled_text(row: &ManagedCallApproval) -> String {
    let what = row.preset.as_deref().unwrap_or("the call");
    format!(
        "[Matrix] Owner cancelled {what} for operation {} after its approval and before it started. Do not submit it again.",
        row.request_id
    )
}

async fn withdraw(
    state: &Arc<AppState>,
    store: &Store,
    parent: &str,
    approval: &str,
) -> anyhow::Result<bool> {
    let row = store.managed_call_approval(parent, approval).await?;
    let withdrawn = match &row {
        Some(row) => {
            let notice = ApprovalNoticeInput {
                notice_text: cancelled_text(row),
                clear_generation: store.session_widget_generation(parent).await?,
            };
            let withdrawn = store.withdraw_deferred_approval(parent, approval, &notice, now_ms());
            let withdrawn = withdrawn.await? == DeferredSettlement::Settled;
            if withdrawn {
                let outcome = ApprovalNoticeOutcome::Declined;
                launch::enqueue_notice(state, row, outcome, &notice.notice_text).await;
            }
            withdrawn
        }
        None => false,
    };
    let approvals = &state.managed_calls.approvals;
    approvals.launches.forget(parent, approval);
    if withdrawn {
        approvals.forget(parent, approval);
    }
    Ok(withdrawn)
}

/// Stored before the approvals go, so that a person finds it if the deletion does not
/// finish, also after a crash. A finished one takes it away with the session. The agent
/// gets nothing.
async fn note_deletion(state: &AppState, parent: &str) -> anyhow::Result<()> {
    let update = json!({
        "sessionUpdate": "notice",
        "severity": "warning",
        "title": DELETION_TITLE,
        "description": DELETION_DETAIL,
    });
    state.hub.push(parent, Event::Update { update });
    let Some(stored) = state.hub.session_store_barrier(parent) else {
        // This process stores no transcript at all.
        return Ok(());
    };
    let stored = tokio::time::timeout(STORED, stored).await;
    ensure!(
        matches!(stored, Ok(Ok(Ok(true)))),
        "the notice of the deletion is not stored yet"
    );
    Ok(())
}

/// The session is deleted for good. Whatever a person was asked, or allowed and did not
/// start yet, is over, as a step of its own before anything else of the session goes.
///
/// # Errors
/// When the Store does not take it. Then nothing was taken back.
pub(in crate::server::managed_calls) async fn withdraw_all(
    state: &AppState,
    store: &Store,
    parent: &str,
) -> anyhow::Result<()> {
    let noted = store.has_open_approval(parent).await?;
    if noted {
        note_deletion(state, parent).await?;
    }
    let withdrawn = store.withdraw_approvals_of_deleted(parent, now_ms());
    let withdrawn = withdrawn.await?;
    if !noted && !withdrawn.is_empty() {
        // Asked at the last moment.
        note_deletion(state, parent).await?;
    }
    let approvals = &state.managed_calls.approvals;
    for approval in &withdrawn {
        approvals.launches.forget(parent, approval);
        approvals.forget(parent, approval);
    }
    show(state, parent);
    Ok(())
}

/// A person's answer to launches that wait. `None`: it is about none of them.
/// Nothing but taking them back can be said.
pub(super) async fn answer(
    state: &Arc<AppState>,
    parent: &str,
    decision: Decision,
    presented: Option<&[String]>,
) -> Option<Decided> {
    let launches = &state.managed_calls.approvals.launches;
    let ids = launches.presented(parent, presented?);
    if ids.is_empty() {
        return None;
    }
    let store = state.store.as_ref()?;
    if decision != Decision::Decline {
        return Some(Decided::Stale);
    }
    let mut decided = Decided::Stale;
    for id in ids {
        match withdraw(state, store, parent, &id).await {
            Ok(true) => decided = Decided::Applied,
            Ok(false) => {}
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(
                    session = parent,
                    approval = id,
                    error,
                    "a launch still waits"
                );
                return Some(Decided::Unavailable);
            }
        }
    }
    Some(decided)
}

#[cfg(test)]
pub(in crate::server) mod tests;
