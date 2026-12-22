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
/// Initial retry backoff after a failed Pack turn (15 s, > 5 s poll interval).
pub(crate) const INITIAL_FAILURE_BACKOFF_MS: i64 = 15_000;
/// Maximum retry backoff after repeated failed Pack turns (5 minutes).
pub(crate) const MAX_FAILURE_BACKOFF_MS: i64 = 5 * 60 * 1_000;
const OBSERVE_INTERVAL: Duration = Duration::from_secs(5);

pub(crate) fn failure_backoff_ms(consecutive_failures: u32) -> i64 {
    let shift = consecutive_failures.saturating_sub(1).min(10);
    INITIAL_FAILURE_BACKOFF_MS
        .saturating_mul(1_i64 << shift)
        .min(MAX_FAILURE_BACKOFF_MS)
}

#[derive(Clone, Debug)]
struct CachedObservation {
    fact_digest: String,
    notice: Option<SupervisorNotice>,
    next_due_at_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug)]
struct FailureBackoff {
    consecutive_failures: u32,
    retry_after_ms: i64,
}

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
    observations: parking_lot::RwLock<HashMap<String, CachedObservation>>,
    backoffs: parking_lot::RwLock<HashMap<String, FailureBackoff>>,
    session_locks: parking_lot::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    session_rev: AtomicU64,
    #[cfg(test)]
    turn_attempts: AtomicU64,
    degraded: parking_lot::RwLock<Option<String>>,
    wake: Notify,
}

impl Runtime {
    pub fn attach_home(&self, home: Arc<HomeAdmissionHttpService>) {
        *self.home.write() = Some(home);
        self.observations.write().clear();
        self.backoffs.write().clear();
        self.clear_degraded();
    }

    #[cfg(test)]
    pub(crate) fn detach_home(&self) {
        *self.home.write() = None;
        self.observations.write().clear();
        self.backoffs.write().clear();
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
        self.observations.write().remove(session_id);
        self.backoffs.write().remove(session_id);
        let mut locks = self.session_locks.lock();
        if locks
            .get(session_id)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(session_id);
        }
    }

    fn session_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.session_locks.lock();
        Arc::clone(
            locks
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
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

    fn cached_if_unchanged(
        &self,
        session_id: &str,
        fact_digest: &str,
        next_due_at_ms: Option<i64>,
        now_ms: i64,
    ) -> Option<Option<Box<SupervisorNotice>>> {
        if self.backoffs.read().contains_key(session_id) {
            return None;
        }
        let mut observations = self.observations.write();
        let entry = observations.get_mut(session_id)?;
        let threshold_due = entry.next_due_at_ms.is_some_and(|due| now_ms >= due);
        if entry.fact_digest != fact_digest || threshold_due {
            return None;
        }
        // Slide future stale deadline forward if cached usage refreshed with
        // unchanged facts; fixed thresholds (delegated wait, reset) stay equal.
        entry.next_due_at_ms = next_due_at_ms;
        Some(refresh_cached_notice(entry.notice.as_ref(), now_ms))
    }

    fn is_backed_off(&self, session_id: &str, now_ms: i64) -> bool {
        self.backoffs
            .read()
            .get(session_id)
            .is_some_and(|backoff| now_ms < backoff.retry_after_ms)
    }

    fn record_failure(&self, session_id: &str, now_ms: i64, reason: String) {
        self.mark_degraded(reason);
        let mut backoffs = self.backoffs.write();
        let failures = backoffs
            .get(session_id)
            .map_or(1, |prev| prev.consecutive_failures.saturating_add(1));
        let delay_ms = failure_backoff_ms(failures);
        backoffs.insert(
            session_id.to_owned(),
            FailureBackoff {
                consecutive_failures: failures,
                retry_after_ms: now_ms.saturating_add(delay_ms),
            },
        );
    }

    fn record_success(&self, session_id: &str, observation: CachedObservation) {
        self.clear_degraded();
        self.backoffs.write().remove(session_id);
        self.observations
            .write()
            .insert(session_id.to_owned(), observation);
    }

    #[cfg(test)]
    pub(crate) fn cached_notice(&self, session_id: &str) -> Option<SupervisorNotice> {
        self.observations
            .read()
            .get(session_id)
            .and_then(|entry| entry.notice.clone())
    }

    #[cfg(test)]
    pub(crate) fn turn_attempts(&self) -> u64 {
        self.turn_attempts.load(Ordering::Acquire)
    }
}

fn refresh_cached_notice(
    notice: Option<&SupervisorNotice>,
    now_ms: i64,
) -> Option<Box<SupervisorNotice>> {
    let mut cloned = notice?.clone();
    for child in &mut cloned.delegated_children {
        child.waiting_ms = now_ms.saturating_sub(child.started_at_ms).max(0);
    }
    Some(Box::new(cloned))
}

async fn run_pack_turn(
    state: &AppState,
    home: &HomeAdmissionHttpService,
    meta: &crate::core::SessionMeta,
    mut snap: SupervisionSnapshot,
) -> Result<SupervisorActorState, String> {
    let rev = state.session_supervisor.next_session_rev();
    snap.session_rev = rev;
    let input = serde_json::to_value(&snap)
        .map_err(|error| format!("snapshot serialization failed: {error}"))?;
    let actor = actor_id(&meta.id);
    let op_id = format!("sup-{}-{rev}-{:016x}", meta.id, rand::random::<u64>());
    #[cfg(test)]
    state
        .session_supervisor
        .turn_attempts
        .fetch_add(1, Ordering::AcqRel);
    home.component_turn(COMPONENT, &actor, &op_id, input)
        .await
        .map_err(|error| format!("component_turn failed: {error}"))?;
    let raw_state = home
        .local_state(&actor)
        .await
        .map_err(|error| format!("actor state unreadable: {error}"))?
        .ok_or_else(|| "actor state missing after turn".to_owned())?;
    let actor_state = serde_json::from_value::<SupervisorActorState>(raw_state)
        .map_err(|error| format!("actor state malformed: {error}"))?;
    if actor_state.session_id != meta.id {
        return Err("actor state sessionId mismatch".to_owned());
    }
    Ok(actor_state)
}

pub fn actor_id(session_id: &str) -> String {
    format!("supervisor:{session_id}")
}

/// Observe one session once through the `session-supervisor` Pack, using an
/// explicit `now_ms`. Creates no actor when globally disabled, opted out,
/// deleted/ineligible, or when the Pack is unavailable. Skips the ledger turn
/// and serves the cached view whenever non-volatile facts are unchanged and no
/// time threshold is due.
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
    let lock = state.session_supervisor.session_lock(&meta.id);
    let _guard = lock.lock().await;

    let built = snapshot::build_snapshot(state, &meta, 0, now_ms, is_replay).await;
    if let Some(cached_notice) = state.session_supervisor.cached_if_unchanged(
        &meta.id,
        &built.fact_digest,
        built.next_due_at_ms,
        now_ms,
    ) {
        return ObserveOutcome::Observed {
            notice: cached_notice,
            notified: 0,
        };
    }
    if state.session_supervisor.is_backed_off(&meta.id, now_ms) {
        return ObserveOutcome::PackUnavailable;
    }
    let actor_state = match run_pack_turn(state, &home, &meta, built.snapshot).await {
        Ok(parsed) => parsed,
        Err(reason) => {
            state
                .session_supervisor
                .record_failure(&meta.id, now_ms, reason);
            return ObserveOutcome::PackUnavailable;
        }
    };
    state.session_supervisor.record_success(
        &meta.id,
        CachedObservation {
            fact_digest: built.fact_digest,
            notice: actor_state.notice.clone(),
            next_due_at_ms: built.next_due_at_ms,
        },
    );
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
