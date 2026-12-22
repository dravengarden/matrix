//! Observation-only per-session Supervisor (`session-supervisor` Pack).
//!
//! One lazy actor `supervisor:<session_id>` is created ONLY when
//! `sessions.supervisor_enabled` is true and the owner explicitly opts the
//! session in. Facts flow strictly one way from existing Controller state and
//! cached usage into the Pack via explicit `component_turn("session-supervisor", …)`.
//! Nothing is written into the Hub.

use super::AppState;
use super::home_admission_http::HomeAdmissionHttpService;
use crate::config::schema::SESSIONS_SUPERVISOR_ENABLED;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Notify;

pub mod http;
mod notify;
pub(crate) mod snapshot;
#[cfg(test)]
mod tests;

pub(in crate::server) use notify::notification_still_waits;
pub use snapshot::{DelegatedChildWatchFact, QuotaHoldFact, SupervisionSnapshot, UsableAgentFact};

/// Explicit Home Pack component running the `session-supervisor` Pack.
pub const COMPONENT: &str = "session-supervisor";
/// Delegated executor quota-hold wait threshold (10 minutes).
pub const DELEGATED_QUOTA_WAIT_MS: i64 = 10 * 60 * 1_000;
const OBSERVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveDelegatedBlock {
    pub child_session_id: String,
    pub child_title: String,
    pub prompt_id: String,
    pub task_id: Option<String>,
    pub started_at_ms: i64,
    pub waiting_ms: i64,
    pub cause_id: String,
    pub cause_epoch: String,
    pub account_id: Option<String>,
    pub provider_id: Option<String>,
    pub quota_group: Option<String>,
    pub reason: String,
    pub reset_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorNotice {
    pub case_kind: String,
    pub cause_id: String,
    pub cause_epoch: String,
    pub account_id: Option<String>,
    pub provider_id: Option<String>,
    pub quota_group: Option<String>,
    pub reason: String,
    pub reset_at_ms: Option<i64>,
    pub usable_agents: Vec<UsableAgentFact>,
    pub delegated_children: Vec<ActiveDelegatedBlock>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationProposal {
    pub case_kind: String,
    pub cause_id: String,
    pub cause_epoch: String,
    pub account_id: Option<String>,
    pub provider_id: Option<String>,
    pub reason: String,
    pub reset_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SupervisorActorState {
    pub session_id: String,
    pub incarnation: i64,
    pub clear_gen: i64,
    pub last_session_rev: u64,
    pub last_account_control_rev: i64,
    pub last_observed_at_ms: i64,
    pub notice: Option<SupervisorNotice>,
    pub notified_causes: Vec<String>,
    pub pending_notifications: Vec<NotificationProposal>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ObserveOutcome {
    GlobalDisabled,
    OptedOut,
    Ineligible,
    PackUnavailable,
    Observed {
        notice: Option<Box<SupervisorNotice>>,
        notified: usize,
    },
}

#[derive(Default)]
pub struct Runtime {
    home: parking_lot::RwLock<Option<Arc<HomeAdmissionHttpService>>>,
    opted_in: parking_lot::RwLock<HashMap<String, BTreeSet<String>>>,
    views: parking_lot::RwLock<HashMap<String, SupervisorNotice>>,
    session_rev: AtomicU64,
    degraded: parking_lot::RwLock<Option<String>>,
    wake: Notify,
}

impl Runtime {
    pub fn attach_home(&self, home: Arc<HomeAdmissionHttpService>) {
        *self.home.write() = Some(home);
    }

    #[cfg(test)]
    pub(crate) fn detach_home(&self) {
        *self.home.write() = None;
    }

    pub fn home(&self) -> Option<Arc<HomeAdmissionHttpService>> {
        self.home.read().clone()
    }

    pub async fn pack_available(&self) -> bool {
        let Some(home) = self.home() else {
            return false;
        };
        home.runs_component(COMPONENT).await && self.degraded.read().is_none()
    }

    pub fn set_cached_opt_in(&self, owner: &str, session_id: &str, enabled: bool) {
        let mut map = self.opted_in.write();
        if enabled {
            if map
                .entry(owner.to_owned())
                .or_default()
                .insert(session_id.to_owned())
            {
                self.wake.notify_one();
            }
        } else if let Some(set) = map.get_mut(owner) {
            set.remove(session_id);
            if set.is_empty() {
                map.remove(owner);
            }
        }
    }

    pub fn clear_view(&self, session_id: &str) {
        self.views.write().remove(session_id);
    }

    pub fn replace_opt_ins(&self, entries: Vec<(String, BTreeSet<String>)>) {
        let mut map = self.opted_in.write();
        map.clear();
        for (owner, sessions) in entries {
            if !sessions.is_empty() {
                map.insert(owner, sessions);
            }
        }
    }

    pub fn opted_in_sessions_for(&self, owner: &str) -> Vec<String> {
        self.opted_in
            .read()
            .get(owner)
            .map_or_default(|set| set.iter().cloned().collect())
    }

    fn all_opted_in_sessions(&self) -> Vec<String> {
        self.opted_in
            .read()
            .values()
            .flat_map(|set| set.iter().cloned())
            .collect()
    }

    fn next_session_rev(&self) -> u64 {
        self.session_rev.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn mark_degraded(&self, reason: String) {
        let mut slot = self.degraded.write();
        if slot.as_deref() != Some(reason.as_str()) {
            tracing::warn!(component = COMPONENT, %reason, "session-supervisor Pack unavailable; degrading safely");
            *slot = Some(reason);
        }
    }

    fn clear_degraded(&self) {
        *self.degraded.write() = None;
    }

    #[cfg(test)]
    pub(crate) fn cached_notice(&self, session_id: &str) -> Option<SupervisorNotice> {
        self.views.read().get(session_id).cloned()
    }
}

pub fn actor_id(session_id: &str) -> String {
    format!("supervisor:{session_id}")
}

/// Observe one session once through the `session-supervisor` Pack, using an
/// explicit `now_ms`. Creates no actor when globally disabled, opted out,
/// deleted/ineligible, or when the Pack is unavailable.
pub async fn observe_session_at(
    state: &AppState,
    session_id: &str,
    now_ms: i64,
    is_replay: bool,
) -> ObserveOutcome {
    if !state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
        state.session_supervisor.clear_view(session_id);
        return ObserveOutcome::GlobalDisabled;
    }
    let Some(info) = state.hub.session_info(session_id) else {
        state.session_supervisor.clear_view(session_id);
        return ObserveOutcome::Ineligible;
    };
    let meta = info.meta;
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return ObserveOutcome::Ineligible;
    };
    if meta.system
        || meta.closing
        || meta.trashed_at_ms.is_some()
        || state.hub.is_managed_child(&meta.id)
    {
        state.session_supervisor.clear_view(session_id);
        return ObserveOutcome::Ineligible;
    }
    let opted_in = match state.store.as_ref() {
        Some(store) => store
            .session_supervisor_opt_in(owner, &meta.id)
            .await
            .unwrap_or(false),
        None => false,
    };
    state
        .session_supervisor
        .set_cached_opt_in(owner, &meta.id, opted_in);
    if !opted_in {
        state.session_supervisor.clear_view(session_id);
        return ObserveOutcome::OptedOut;
    }
    let Some(home) = state.session_supervisor.home() else {
        return ObserveOutcome::PackUnavailable;
    };
    if !home.runs_component(COMPONENT).await {
        state
            .session_supervisor
            .mark_degraded("component not configured on Home".into());
        return ObserveOutcome::PackUnavailable;
    }
    let rev = state.session_supervisor.next_session_rev();
    let snap = snapshot::build_snapshot(state, &meta, rev, now_ms, is_replay).await;
    let Ok(input) = serde_json::to_value(&snap) else {
        return ObserveOutcome::PackUnavailable;
    };
    let actor = actor_id(&meta.id);
    let op_id = format!("sup-{}-{rev}-{:016x}", meta.id, rand::random::<u64>());
    if let Err(error) = home.component_turn(COMPONENT, &actor, &op_id, input).await {
        state
            .session_supervisor
            .mark_degraded(format!("component_turn failed: {error}"));
        return ObserveOutcome::PackUnavailable;
    }
    let raw_state = match home.local_state(&actor).await {
        Ok(Some(value)) => value,
        Ok(None) => {
            state
                .session_supervisor
                .mark_degraded("actor state missing after turn".into());
            return ObserveOutcome::PackUnavailable;
        }
        Err(error) => {
            state
                .session_supervisor
                .mark_degraded(format!("actor state unreadable: {error}"));
            return ObserveOutcome::PackUnavailable;
        }
    };
    let actor_state = match serde_json::from_value::<SupervisorActorState>(raw_state) {
        Ok(parsed) if parsed.session_id == meta.id => parsed,
        Ok(_) => {
            state
                .session_supervisor
                .mark_degraded("actor state sessionId mismatch".into());
            return ObserveOutcome::PackUnavailable;
        }
        Err(error) => {
            state
                .session_supervisor
                .mark_degraded(format!("actor state malformed: {error}"));
            return ObserveOutcome::PackUnavailable;
        }
    };
    state.session_supervisor.clear_degraded();
    if let Some(notice) = actor_state.notice.as_ref() {
        state
            .session_supervisor
            .views
            .write()
            .insert(meta.id.clone(), notice.clone());
    } else {
        state.session_supervisor.clear_view(&meta.id);
    }
    let mut notified = 0;
    if !is_replay {
        for proposal in &actor_state.pending_notifications {
            if notify::record_if_still_waiting(state, &meta, proposal, now_ms).await {
                notified += 1;
            }
        }
    }
    ObserveOutcome::Observed {
        notice: actor_state.notice.map(Box::new),
        notified,
    }
}

pub async fn observe_session(
    state: &AppState,
    session_id: &str,
    is_replay: bool,
) -> ObserveOutcome {
    observe_session_at(
        state,
        session_id,
        chrono::Utc::now().timestamp_millis(),
        is_replay,
    )
    .await
}

/// Start the background read-only observer for opted-in sessions.
/// Safe when Home is absent or does not run `session-supervisor`.
pub async fn start(state: &Arc<AppState>, home: Option<&Arc<HomeAdmissionHttpService>>) {
    if let Some(home) = home {
        state.session_supervisor.attach_home(Arc::clone(home));
    }
    if let Some(store) = state.store.as_ref()
        && let Ok(entries) = store.all_session_supervisor_opt_ins().await
    {
        state.session_supervisor.replace_opt_ins(entries);
    }
    // Initial replay pass marks pre-existing active holds without notifying.
    let initial = state.session_supervisor.all_opted_in_sessions();
    for session_id in initial {
        let _ = observe_session(state, &session_id, true).await;
    }
    let state = Arc::clone(state);
    let mut shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(OBSERVE_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {}
                _ = state.session_supervisor.wake.notified() => {}
            }
            if !state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
                continue;
            }
            if let Some(store) = state.store.as_ref()
                && let Ok(entries) = store.all_session_supervisor_opt_ins().await
            {
                state.session_supervisor.replace_opt_ins(entries);
            }
            let sessions = state.session_supervisor.all_opted_in_sessions();
            for session_id in sessions {
                let _ = observe_session(&state, &session_id, false).await;
            }
        }
    });
}
