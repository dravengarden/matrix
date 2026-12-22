//! Observation-only per-session Supervisor (`session-supervisor` Pack).
//!
//! One lazy actor `supervisor:<session_id>` is created ONLY when
//! `sessions.supervisor_enabled` is true and the owner explicitly opts the
//! session in. Facts flow strictly one way from existing Controller state and
//! cached usage into the Pack via explicit `component_turn("session-supervisor", …)`.
//! Nothing is written into the Hub.

use super::AppState;
use super::home_admission_http::HomeAdmissionHttpService;
use crate::account_controls;
use crate::config::schema::SESSIONS_SUPERVISOR_ENABLED;
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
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
/// Initial retry backoff after a failed Pack turn or DB notification insert (15 s).
pub(crate) const INITIAL_FAILURE_BACKOFF_MS: i64 = 15_000;
/// Maximum retry backoff after repeated failures (5 minutes).
pub(crate) const MAX_FAILURE_BACKOFF_MS: i64 = 5 * 60 * 1_000;
const OBSERVE_INTERVAL: Duration = Duration::from_secs(5);
const REPLAY_CONCURRENCY: usize = 4;
const MAX_NOTIFY_RETRIES: u32 = 20;
const MAX_ACTIVE_OUTAGES: usize = 512;
const OUTAGE_RETAIN_MS: i64 = 24 * 60 * 60 * 1_000;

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

#[derive(Clone, Debug)]
struct OwnerOptIns {
    revision: i64,
    sessions: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct PendingDelivery {
    proposal: NotificationProposal,
    attempts: u32,
    next_retry_at_ms: i64,
}

#[derive(Clone, Debug)]
struct ActiveOutage {
    cause_id: String,
    cause_epoch: String,
    reset_at_ms: Option<i64>,
    seen_at_ms: i64,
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

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SupervisorActorState {
    pub session_id: String,
    pub incarnation: i64,
    pub clear_gen: i64,
    pub last_session_rev: u64,
    #[serde(default)]
    pub last_account_id: Option<String>,
    pub last_account_control_rev: i64,
    pub last_observed_at_ms: i64,
    #[serde(default = "default_true")]
    pub last_observation_applied: bool,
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
    opted_in: parking_lot::RwLock<HashMap<String, OwnerOptIns>>,
    observations: parking_lot::RwLock<HashMap<String, CachedObservation>>,
    backoffs: parking_lot::RwLock<HashMap<String, FailureBackoff>>,
    pending_deliveries: parking_lot::RwLock<HashMap<String, Vec<PendingDelivery>>>,
    active_outages: parking_lot::RwLock<Vec<ActiveOutage>>,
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

    #[cfg(test)]
    pub(crate) fn clear_active_outages_for_test(&self) {
        self.active_outages.write().clear();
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

    /// Update one session's cached opt-in iff `revision` is not older than the
    /// owner's latest known preference revision. Returns the effective cached
    /// opt-in state after the check.
    pub fn set_cached_opt_in_at_rev(
        &self,
        owner: &str,
        session_id: &str,
        enabled: bool,
        revision: i64,
    ) -> bool {
        let mut map = self.opted_in.write();
        if let Some(existing) = map.get(owner)
            && revision < existing.revision
        {
            return existing.sessions.contains(session_id);
        }
        let entry = map.entry(owner.to_owned()).or_insert_with(|| OwnerOptIns {
            revision,
            sessions: BTreeSet::new(),
        });
        entry.revision = entry.revision.max(revision);
        if enabled {
            if entry.sessions.insert(session_id.to_owned()) {
                self.wake.notify_one();
            }
        } else {
            entry.sessions.remove(session_id);
        }
        enabled
    }

    pub fn clear_view(&self, session_id: &str) {
        self.observations.write().remove(session_id);
        self.backoffs.write().remove(session_id);
        self.pending_deliveries.write().remove(session_id);
        let mut locks = self.session_locks.lock();
        if locks
            .get(session_id)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(session_id);
        }
    }

    pub(super) fn session_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.session_locks.lock();
        Arc::clone(
            locks
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    /// Replace per-owner cached opt-ins from a Store scan while refusing any
    /// owner snapshot whose preference revision is older than a newer local
    /// `PUT` or read.
    pub fn replace_opt_ins_with_revisions(&self, entries: Vec<(String, i64, BTreeSet<String>)>) {
        let mut map = self.opted_in.write();
        let mut seen = HashSet::with_capacity(entries.len());
        for (owner, revision, sessions) in entries {
            seen.insert(owner.clone());
            if let Some(existing) = map.get(&owner)
                && revision < existing.revision
            {
                continue;
            }
            map.insert(owner, OwnerOptIns { revision, sessions });
        }
        map.retain(|owner, entry| seen.contains(owner) || entry.revision > 0);
    }

    pub fn opted_in_sessions_for(&self, owner: &str) -> Vec<String> {
        self.opted_in
            .read()
            .get(owner)
            .map_or_default(|entry| entry.sessions.iter().cloned().collect())
    }

    fn all_opted_in_sessions(&self) -> Vec<String> {
        self.opted_in
            .read()
            .values()
            .flat_map(|entry| entry.sessions.iter().cloned())
            .collect()
    }

    fn raise_session_rev_floor(&self, floor: u64) {
        self.session_rev.fetch_max(floor, Ordering::AcqRel);
    }

    fn next_session_rev(&self) -> u64 {
        self.session_rev.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn has_cached_observation(&self, session_id: &str) -> bool {
        self.observations.read().contains_key(session_id)
    }

    /// Reconcile a confirmed hold's `(cause_id, cause_epoch)` against active
    /// outages so cached usage and enforced controls for one physical outage
    /// share a single durable key even across 5-minute bucket boundaries.
    pub(super) fn reconcile_hold_outage(&self, fact: &mut QuotaHoldFact, now_ms: i64) {
        if fact.status != "confirmed" {
            return;
        }
        let (Some(cause_id), Some(cause_epoch)) =
            (fact.cause_id.as_deref(), fact.cause_epoch.as_deref())
        else {
            return;
        };
        if account_controls::parse_outage_cause_id(cause_id).is_none() {
            return;
        }
        let mut active = self.active_outages.write();
        active.retain(|entry| {
            entry.reset_at_ms.is_none_or(|reset| reset > now_ms)
                && now_ms.saturating_sub(entry.seen_at_ms) <= OUTAGE_RETAIN_MS
        });
        if let Some(existing) = active.iter_mut().find(|entry| {
            account_controls::outage_keys_reconcile(
                &entry.cause_id,
                &entry.cause_epoch,
                entry.reset_at_ms,
                cause_id,
                cause_epoch,
                fact.reset_at_ms,
            )
        }) {
            fact.cause_id = Some(existing.cause_id.clone());
            fact.cause_epoch = Some(existing.cause_epoch.clone());
            existing.seen_at_ms = now_ms;
            if existing.reset_at_ms.is_none() && fact.reset_at_ms.is_some() {
                existing.reset_at_ms = fact.reset_at_ms;
            }
            return;
        }
        if active.len() >= MAX_ACTIVE_OUTAGES {
            active.remove(0);
        }
        active.push(ActiveOutage {
            cause_id: cause_id.to_owned(),
            cause_epoch: cause_epoch.to_owned(),
            reset_at_ms: fact.reset_at_ms,
            seen_at_ms: now_ms,
        });
    }

    fn enqueue_pending_deliveries(
        &self,
        session_id: &str,
        proposals: &[NotificationProposal],
        now_ms: i64,
    ) {
        if proposals.is_empty() {
            return;
        }
        let mut map = self.pending_deliveries.write();
        let queue = map.entry(session_id.to_owned()).or_default();
        for proposal in proposals {
            let duplicate = queue.iter().any(|existing| {
                account_controls::outage_keys_reconcile(
                    &existing.proposal.cause_id,
                    &existing.proposal.cause_epoch,
                    existing.proposal.reset_at_ms,
                    &proposal.cause_id,
                    &proposal.cause_epoch,
                    proposal.reset_at_ms,
                )
            });
            if !duplicate {
                queue.push(PendingDelivery {
                    proposal: proposal.clone(),
                    attempts: 0,
                    next_retry_at_ms: now_ms,
                });
            }
        }
    }

    fn take_due_deliveries(&self, session_id: &str, now_ms: i64) -> Vec<PendingDelivery> {
        let mut map = self.pending_deliveries.write();
        let Some(queue) = map.get_mut(session_id) else {
            return Vec::new();
        };
        let mut due = Vec::new();
        let mut later = Vec::new();
        for item in queue.drain(..) {
            if now_ms >= item.next_retry_at_ms {
                due.push(item);
            } else {
                later.push(item);
            }
        }
        if later.is_empty() {
            map.remove(session_id);
        } else {
            *queue = later;
        }
        due
    }

    fn requeue_deliveries(&self, session_id: &str, retries: Vec<PendingDelivery>) {
        if retries.is_empty() {
            return;
        }
        self.pending_deliveries
            .write()
            .entry(session_id.to_owned())
            .or_default()
            .extend(retries);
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

enum SeedResult {
    NoPending,
    HasPending(Option<Box<SupervisorNotice>>),
}

async fn seed_from_persisted_state(
    state: &AppState,
    home: &HomeAdmissionHttpService,
    session_id: &str,
    now_ms: i64,
) -> Result<SeedResult, String> {
    let raw = home
        .local_state(&actor_id(session_id))
        .await
        .map_err(|error| format!("actor state unreadable: {error}"))?;
    let Some(raw) = raw else {
        return Ok(SeedResult::NoPending);
    };
    let parsed = serde_json::from_value::<SupervisorActorState>(raw)
        .map_err(|error| format!("actor state malformed: {error}"))?;
    if parsed.session_id != session_id {
        return Err("actor state sessionId mismatch".to_owned());
    }
    state
        .session_supervisor
        .raise_session_rev_floor(parsed.last_session_rev);
    if !parsed.pending_notifications.is_empty() {
        state.session_supervisor.enqueue_pending_deliveries(
            session_id,
            &parsed.pending_notifications,
            now_ms,
        );
        return Ok(SeedResult::HasPending(parsed.notice.map(Box::new)));
    }
    Ok(SeedResult::NoPending)
}

async fn drain_pending_deliveries(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    now_ms: i64,
) -> (usize, bool) {
    let due = state
        .session_supervisor
        .take_due_deliveries(&meta.id, now_ms);
    if due.is_empty() {
        return (0, false);
    }
    let mut inserted = 0;
    let mut retries = Vec::new();
    for mut item in due {
        match notify::record_if_still_waiting(state, meta, &item.proposal, now_ms).await {
            notify::DeliveryOutcome::Inserted => inserted += 1,
            notify::DeliveryOutcome::AlreadyRecorded | notify::DeliveryOutcome::NoLongerWaiting => {
            }
            notify::DeliveryOutcome::RetryableFailure(reason) => {
                item.attempts = item.attempts.saturating_add(1);
                if item.attempts < MAX_NOTIFY_RETRIES {
                    let delay = failure_backoff_ms(item.attempts);
                    item.next_retry_at_ms = now_ms.saturating_add(delay);
                    retries.push(item);
                } else {
                    tracing::warn!(
                        session = %meta.id,
                        cause_id = %item.proposal.cause_id,
                        %reason,
                        "dropping session supervisor notification after bounded retries"
                    );
                }
            }
        }
    }
    let still_retrying = !retries.is_empty();
    state
        .session_supervisor
        .requeue_deliveries(&meta.id, retries);
    (inserted, still_retrying)
}

async fn run_pack_turn(
    state: &AppState,
    home: &HomeAdmissionHttpService,
    meta: &crate::core::SessionMeta,
    mut snap: SupervisionSnapshot,
) -> Result<(u64, SupervisorActorState), String> {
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
    Ok((rev, actor_state))
}

pub fn actor_id(session_id: &str) -> String {
    format!("supervisor:{session_id}")
}

/// Observe one session once through the `session-supervisor` Pack, using an
/// explicit `now_ms`. Creates no actor when globally disabled, opted out,
/// deleted/ineligible, or when the Pack is unavailable. Skips the ledger turn
/// and serves the cached view whenever non-volatile facts are unchanged and no
/// time threshold is due, while still draining any pending notification retries.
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
    let lock = state.session_supervisor.session_lock(&meta.id);
    let _guard = lock.lock().await;

    let Some(store) = state.store.as_ref() else {
        return ObserveOutcome::PackUnavailable;
    };
    let (opted_in_db, pref_rev) = match store
        .session_supervisor_opt_in_with_revision(owner, &meta.id)
        .await
    {
        Ok(pair) => pair,
        Err(error) => {
            tracing::warn!(session = %meta.id, %error, "failed to read session supervisor opt-in");
            return ObserveOutcome::PackUnavailable;
        }
    };
    if !state
        .session_supervisor
        .set_cached_opt_in_at_rev(owner, &meta.id, opted_in_db, pref_rev)
    {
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

    let built = snapshot::build_snapshot(state, &meta, 0, now_ms, is_replay).await;
    if let Some(cached_notice) = state.session_supervisor.cached_if_unchanged(
        &meta.id,
        &built.fact_digest,
        built.next_due_at_ms,
        now_ms,
    ) {
        let (notified, _) = drain_pending_deliveries(state, &meta, now_ms).await;
        return ObserveOutcome::Observed {
            notice: cached_notice,
            notified,
        };
    }
    if state.session_supervisor.is_backed_off(&meta.id, now_ms) {
        let _ = drain_pending_deliveries(state, &meta, now_ms).await;
        return ObserveOutcome::PackUnavailable;
    }

    let mut recovered_notified = 0;
    if !state.session_supervisor.has_cached_observation(&meta.id) {
        match seed_from_persisted_state(state, &home, &meta.id, now_ms).await {
            Ok(SeedResult::HasPending(persisted_notice)) => {
                let (notified, still_retrying) =
                    drain_pending_deliveries(state, &meta, now_ms).await;
                recovered_notified += notified;
                if still_retrying {
                    // Preserve persisted pendingNotifications in the ledger until delivery succeeds.
                    return ObserveOutcome::Observed {
                        notice: persisted_notice,
                        notified: recovered_notified,
                    };
                }
            }
            Ok(SeedResult::NoPending) => {}
            Err(reason) => {
                state
                    .session_supervisor
                    .record_failure(&meta.id, now_ms, reason);
                return ObserveOutcome::PackUnavailable;
            }
        }
    }

    let sent_incarnation = built.snapshot.incarnation;
    let sent_clear_gen = built.snapshot.clear_gen;
    let (sent_rev, actor_state) = match run_pack_turn(state, &home, &meta, built.snapshot).await {
        Ok(result) => result,
        Err(reason) => {
            state
                .session_supervisor
                .record_failure(&meta.id, now_ms, reason);
            return ObserveOutcome::PackUnavailable;
        }
    };
    let applied = actor_state.last_observation_applied
        && actor_state.incarnation == sent_incarnation
        && actor_state.clear_gen == sent_clear_gen
        && actor_state.last_session_rev == sent_rev;
    if applied {
        state.session_supervisor.record_success(
            &meta.id,
            CachedObservation {
                fact_digest: built.fact_digest,
                notice: actor_state.notice.clone(),
                next_due_at_ms: built.next_due_at_ms,
            },
        );
    } else {
        state
            .session_supervisor
            .raise_session_rev_floor(actor_state.last_session_rev);
        tracing::warn!(
            session = %meta.id,
            sent_rev,
            actor_rev = actor_state.last_session_rev,
            "session-supervisor observation was not applied; skipping cache"
        );
    }
    if !is_replay && applied && !actor_state.pending_notifications.is_empty() {
        state.session_supervisor.enqueue_pending_deliveries(
            &meta.id,
            &actor_state.pending_notifications,
            now_ms,
        );
    }
    let (drained_notified, _) = drain_pending_deliveries(state, &meta, now_ms).await;
    ObserveOutcome::Observed {
        notice: actor_state.notice.map(Box::new),
        notified: recovered_notified + drained_notified,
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

async fn wait_for_shutdown(shutdown: &mut tokio::sync::watch::Receiver<bool>) {
    loop {
        if *shutdown.borrow() {
            return;
        }
        if shutdown.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

async fn refresh_opt_ins(state: &AppState) {
    if let Some(store) = state.store.as_ref() {
        match store.all_session_supervisor_opt_ins_with_revisions().await {
            Ok(entries) => state
                .session_supervisor
                .replace_opt_ins_with_revisions(entries),
            Err(error) => {
                tracing::warn!(%error, "failed to refresh session-supervisor opt-ins");
            }
        }
    }
}

async fn observe_batch_cancellable(
    state: &Arc<AppState>,
    sessions: Vec<String>,
    is_replay: bool,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
) {
    if sessions.is_empty() || *shutdown.borrow() {
        return;
    }
    let work =
        futures::stream::iter(sessions).for_each_concurrent(REPLAY_CONCURRENCY, |session_id| {
            let state = Arc::clone(state);
            async move {
                let _ = observe_session(&state, &session_id, is_replay).await;
            }
        });
    tokio::select! {
        _ = work => {}
        _ = wait_for_shutdown(shutdown) => {}
    }
}

async fn run_observer_loop(state: Arc<AppState>) {
    let mut shutdown = state.shutdown.clone();
    if *shutdown.borrow() {
        return;
    }
    if let Some(store) = state.store.as_ref() {
        match store.prune_orphaned_session_supervisor_opt_ins().await {
            Ok(pruned) if pruned > 0 => {
                tracing::info!(pruned, "pruned orphaned session-supervisor opt-ins");
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "failed to prune orphaned session-supervisor opt-ins");
            }
        }
    }
    if state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
        refresh_opt_ins(&state).await;
        let initial = state.session_supervisor.all_opted_in_sessions();
        observe_batch_cancellable(&state, initial, true, &mut shutdown).await;
    }
    let mut interval = tokio::time::interval(OBSERVE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate first tick so we wait OBSERVE_INTERVAL after replay.
    interval.tick().await;
    loop {
        tokio::select! {
            _ = wait_for_shutdown(&mut shutdown) => break,
            _ = interval.tick() => {}
            _ = state.session_supervisor.wake.notified() => {}
        }
        if *shutdown.borrow() || !state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
            continue;
        }
        refresh_opt_ins(&state).await;
        let sessions = state.session_supervisor.all_opted_in_sessions();
        observe_batch_cancellable(&state, sessions, false, &mut shutdown).await;
    }
}

/// Start the background read-only observer for opted-in sessions without
/// blocking Controller readiness on the Pack. Safe when Home is absent or does
/// not run `session-supervisor`.
pub async fn start(state: &Arc<AppState>, home: Option<&Arc<HomeAdmissionHttpService>>) {
    if let Some(home) = home {
        state.session_supervisor.attach_home(Arc::clone(home));
    }
    tokio::spawn(run_observer_loop(Arc::clone(state)));
}
