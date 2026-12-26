//! Conservative worker accounting after either shared restore decision.
use super::{NoticeDeliveryState, Session, Turn, WorkersView, rules};
use crate::store::subagents::{
    SubagentCleanupState as Cleanup, SubagentState as State, SubagentTurnState,
};
use std::collections::{BTreeMap, BTreeSet};

/// One process may hold a different account or Machine after a divergent restore.
/// Never let a coincident worker ID discharge the other obligation.
pub(super) fn identity(s: &Session) -> String {
    serde_json::json!([
        s.subagent_id,
        s.parent_session_id,
        s.child_session_id,
        s.owner_user_id,
        s.provider_account_id,
        s.runtime_machine_id,
        s.operation_id
    ])
    .to_string()
}

fn stop(s: &mut Session) {
    s.state = State::Stopping;
    s.cleanup_state = Cleanup::Unconfirmed;
    s.killed_at_ms = None;
}

fn advance(s: &mut Session, seq: i64) {
    s.turn_count = s.turn_count.max(seq);
    s.active_turn_seq = s.active_turn_seq.max(seq);
}

fn merge_progress(s: &mut Session, other: &Session) {
    advance(s, other.turn_count.max(other.active_turn_seq));
    s.snapshot_revision = s.snapshot_revision.max(other.snapshot_revision);
    if rules::held(s) || rules::held(other) {
        stop(s);
    } else if other.state == State::Killed {
        s.state = State::Killed;
        s.killed_at_ms = other.killed_at_ms.or(s.killed_at_ms);
    }
}

pub(super) fn detached(mut s: Session) -> Session {
    stop(&mut s);
    s.last_report = None;
    s.last_error = None;
    s.workspace_path.clear();
    s.role.clear();
    s.branch_name = None;
    s.model = None;
    s.enable_write_tools = false;
    s.enable_mcp_tools = false;
    s
}

/// Keep the chosen rows, but never take a negative observation of a process
/// (even a confirmed kill in a different history) as evidence that it is gone.
fn workers(kept: &mut WorkersView, other: Option<&WorkersView>, parents: &BTreeSet<String>) {
    let mut pending = BTreeMap::new();
    let mut sessions = BTreeMap::new();
    for mut s in std::mem::take(&mut kept.sessions) {
        let seq = s.active_turn_seq.max(s.turn_count);
        advance(&mut s, seq);
        if rules::held(&s) {
            stop(&mut s);
        }
        sessions.insert(identity(&s), s);
    }
    let starts: BTreeSet<_> = sessions
        .values()
        .map(|s| (s.parent_session_id.clone(), s.operation_id.clone()))
        .collect();
    let children: BTreeSet<_> = sessions
        .values()
        .map(|s| s.child_session_id.clone())
        .collect();
    let ids: BTreeSet<_> = sessions.values().map(|s| s.subagent_id.clone()).collect();
    if let Some(other) = other {
        for s in &other.sessions {
            let key = identity(s);
            if let Some(chosen) = sessions.get_mut(&key) {
                merge_progress(chosen, s);
            } else if rules::held(s) {
                let mut extra = s.clone();
                stop(&mut extra);
                if ids.contains(&s.subagent_id)
                    || children.contains(&s.child_session_id)
                    || starts.contains(&(s.parent_session_id.clone(), s.operation_id.clone()))
                {
                    pending.insert(key, detached(extra));
                } else {
                    sessions.insert(key, extra);
                }
            }
        }
    }
    let existing = std::mem::take(&mut kept.detached);
    for s in existing
        .iter()
        .chain(other.into_iter().flat_map(|rows| &rows.detached))
    {
        let key = identity(s);
        if let Some(chosen) = sessions.get_mut(&key) {
            merge_progress(chosen, s);
        } else {
            pending
                .entry(key)
                .and_modify(|prior| merge_progress(prior, s))
                .or_insert_with(|| s.clone());
        }
    }
    // Completion IDs use only worker ID and sequence. Reserve every observed
    // number, including a later turn whose conflicting row cannot be copied.
    let mut last = BTreeMap::new();
    for t in kept
        .turns
        .iter()
        .chain(other.into_iter().flat_map(|rows| &rows.turns))
    {
        let seq = last.entry(&t.subagent_id).or_insert(t.turn_seq);
        *seq = (*seq).max(t.turn_seq);
    }
    for s in sessions.values_mut().chain(pending.values_mut()) {
        if let Some(&seq) = last.get(&s.subagent_id) {
            advance(s, seq);
        }
    }
    for (key, s) in sessions {
        if !parents.contains(&s.parent_session_id) && rules::held(&s) {
            pending.insert(key, detached(s));
        } else {
            kept.sessions.push(s);
        }
    }
    kept.sessions
        .sort_by(|a, b| a.subagent_id.cmp(&b.subagent_id));
    kept.detached = pending.into_values().collect();
}

fn merge_cancel(t: &mut Turn, old: &Turn) {
    if old.operation_id != t.operation_id || old.args_hash != t.args_hash {
        return;
    }
    if old.state == SubagentTurnState::Stopped {
        t.state = SubagentTurnState::Stopped;
        t.finished_at_ms = old.finished_at_ms.or(t.finished_at_ms);
    }
    if old.cancel_operation_id.is_some()
        && (t.cancel_operation_id.is_none()
            || (t.cancel_operation_id == old.cancel_operation_id
                && old.cancel_state.as_deref() == Some("settled")))
    {
        t.cancel_operation_id.clone_from(&old.cancel_operation_id);
        t.cancel_requested_at_ms = old.cancel_requested_at_ms;
        t.cancel_error.clone_from(&old.cancel_error);
    }
}

fn turns(kept: &mut WorkersView, other: Option<&WorkersView>) {
    let sessions: BTreeMap<_, _> = kept
        .sessions
        .iter()
        .map(|s| (s.subagent_id.clone(), s))
        .collect();
    let mut turns = BTreeMap::new();
    let mut operations = BTreeSet::new();
    for t in std::mem::take(&mut kept.turns) {
        if sessions.contains_key(&t.subagent_id) {
            operations.insert((t.subagent_id.clone(), t.operation_id.clone()));
            turns.insert((t.subagent_id.clone(), t.turn_seq), t);
        }
    }
    if let Some(other) = other {
        for t in &other.turns {
            let Some(s) = sessions.get(&t.subagent_id) else {
                continue;
            };
            if other
                .session(&t.subagent_id)
                .is_none_or(|old| identity(old) != identity(s))
            {
                continue;
            }
            let key = (t.subagent_id.clone(), t.turn_seq);
            if let Some(chosen) = turns.get_mut(&key) {
                merge_cancel(chosen, t);
            } else if operations.insert((t.subagent_id.clone(), t.operation_id.clone())) {
                turns.insert(key, t.clone());
            }
        }
    }
    for mut t in turns.into_values() {
        if matches!(
            t.state,
            SubagentTurnState::Starting | SubagentTurnState::Running
        ) {
            t.state = SubagentTurnState::Failed;
            t.error = Some("worker outcome unknown after restore".into());
        }
        if t.cancel_operation_id.is_some() {
            t.cancel_state = Some("settled".into());
        }
        kept.turns.push(t);
    }
    kept.notices
        .retain(|n| sessions.contains_key(&n.subagent_id));
}

pub(super) fn uncertain(
    mut kept: WorkersView,
    other: Option<&WorkersView>,
    parents: &BTreeSet<String>,
) -> WorkersView {
    workers(&mut kept, other, parents);
    turns(&mut kept, other);
    let killed: BTreeSet<_> = kept
        .sessions
        .iter()
        .filter(|s| s.state == State::Killed)
        .map(|s| s.subagent_id.as_str())
        .collect();
    for n in &mut kept.notices {
        if n.state == NoticeDeliveryState::Consumed {
            continue;
        }
        let prior = other.and_then(|rows| {
            rows.notices.iter().find(|old| {
                old.completion_id == n.completion_id
                    && old.parent_session_id == n.parent_session_id
                    && old.clear_generation == n.clear_generation
            })
        });
        if let Some(old) = prior.filter(|old| old.state == NoticeDeliveryState::Consumed) {
            n.state = NoticeDeliveryState::Consumed;
            n.reason.clone_from(&old.reason);
            n.echo_seq = old.echo_seq.or(n.echo_seq);
            continue;
        }
        if n.state != NoticeDeliveryState::Enqueued {
            continue;
        }
        if killed.contains(n.subagent_id.as_str()) {
            n.state = NoticeDeliveryState::Consumed;
            n.reason = Some("subagent_killed".into());
            continue;
        }
        // A later claim may exist only on the side being discarded.
        if let Some(prior) = prior
            && n.dispatch_started_at_ms.is_none()
            && n.dispatch_command_id.is_none()
            && n.dispatch_worker_epoch.is_none()
            && n.echo_seq.is_none()
        {
            n.dispatch_started_at_ms = prior.dispatch_started_at_ms;
            n.dispatch_command_id.clone_from(&prior.dispatch_command_id);
            n.dispatch_worker_epoch
                .clone_from(&prior.dispatch_worker_epoch);
            n.echo_seq = prior.echo_seq;
        }
        n.state = NoticeDeliveryState::Unknown;
        n.reason = Some("restore_unconfirmed".into());
    }
    kept
}
