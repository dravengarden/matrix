//! Hub state behind a context renewal (see [`crate::context_rollover`]).
use super::{Envelope, Event, Hub, SessionMeta, StoreWrite, configuration_behavior};

/// Verified evidence from a live gateway `provider-cache-status` check bound
/// to the exact Machine, gateway configuration, session activity instant, and
/// worker epoch captured before the RPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepaliveInactiveProof {
    pub machine_id: String,
    pub configuration: cowboy_provider_sdk::ConfigurationBehavior,
    pub last_activity: std::time::Instant,
    pub worker_epoch: String,
}
use super::rule_inputs::{rule_now, rule_status};
use crate::agent_model::SessionUsage;
use crate::context_rollover::{Digest, MARKER};
use crate::matrix_session_rules::context::{self, Command, ContextUsage, NativeContext, Reading};
pub(super) use crate::matrix_session_rules::context::{
    Boundary as HistoryBoundary, Compaction as CompactionUsage, UsageEvidence,
};
use crate::matrix_session_rules::{Rules, settled};

/// How transcript events move a [`HistoryBoundary`].
pub(super) trait BoundaryEvents: Sized {
    fn from_log(log: &[Envelope], reached_start: bool) -> Self;
    fn from_event(event: &Event) -> Option<Self>;
}

impl BoundaryEvents for HistoryBoundary {
    fn from_log(log: &[Envelope], reached_start: bool) -> Self {
        log.iter()
            .rev()
            .find_map(|entry| Self::from_event(&entry.event))
            .unwrap_or(if reached_start {
                Self::Known(None)
            } else {
                Self::Unknown
            })
    }

    fn from_event(event: &Event) -> Option<Self> {
        let Event::Update { update } = event else {
            return None;
        };
        match update["sessionUpdate"].as_str()? {
            MARKER => Some(Self::Known(update["before"].as_u64())),
            kind if crate::context_rollover::is_boundary_update(kind) => Some(Self::Known(None)),
            _ => None,
        }
    }
}

fn native_context(meta: &SessionMeta) -> Option<NativeContext> {
    Some(NativeContext {
        native_id: meta.agent_session_id.clone()?,
        provider_generation: meta.provider_generation_digest.clone(),
    })
}

fn reading(usage: SessionUsage) -> Reading {
    Reading {
        used: usage.used,
        size: usage.size,
        raw: usage.raw,
        observed_at_ms: usage.observed_at_ms,
        compacted_at_ms: usage.compacted_at_ms,
    }
}

fn session_usage(reading: Reading) -> SessionUsage {
    SessionUsage {
        used: reading.used,
        size: reading.size,
        raw: reading.raw,
        observed_at_ms: reading.observed_at_ms,
        compacted_at_ms: reading.compacted_at_ms,
    }
}

impl Hub {
    /// Decide and install one context-usage step, then publish a changed
    /// reading: persisted, so a dormant session or a restart shows the same.
    fn settle_context_usage(
        &self,
        session_id: &str,
        command: impl FnOnce(&SessionMeta) -> Command,
    ) {
        let changed = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let command = command(&s.meta);
            let state = context::State {
                usage: s.meta.usage.clone().map(reading),
                compaction: s.compaction_usage,
                evidence: s.usage_evidence.take(),
            };
            let outcome = settled(ContextUsage::decide(&state, command, rule_now()));
            s.compaction_usage = outcome.state.compaction;
            s.usage_evidence = outcome.state.evidence;
            if outcome.events.contains(&context::Event::ModelActive) {
                s.last_model_activity = Some(std::time::Instant::now());
            }
            let changed = outcome.events.contains(&context::Event::ReadingChanged);
            if changed && let Some(usage) = outcome.state.usage.map(session_usage) {
                s.meta.context_used = usage.used;
                s.meta.context_size = usage.size;
                s.meta.usage = Some(usage.clone());
                // Queued under the session lock, so a concurrent Clear's reset
                // cannot be overtaken in storage by this reading.
                if let Some(tx) = self.inner.store_tx.as_ref() {
                    let _ = tx.send(StoreWrite::UpdateSessionUsage {
                        session_id: session_id.to_owned(),
                        usage: Some(usage),
                    });
                }
            }
            changed
        };
        if changed {
            self.broadcast_session(session_id);
        }
    }

    /// Follow a compaction's lifecycle from the session's own events. A
    /// completion with no usage reported since the compaction began marks the
    /// reading stale: the meter shows it as unknown and no renewal decision
    /// reads it, until the agent's next real `usage_update` replaces it.
    pub(super) fn observe_compaction(&self, session_id: &str, event: &Event) {
        let command = match event {
            Event::Update { update } => Command::from_update(update),
            Event::TurnEnd { .. } => Some(Command::CompactionEnded),
            _ => None,
        };
        if let Some(command) = command {
            self.settle_context_usage(session_id, |_| command);
        }
    }

    /// A committed boundary stays known when the hot tail rolls forward.
    /// A restored, truncated tail may need the newest durable marker.
    pub fn observes_rollover_boundary(&self, session_id: &str, boundary: u64) -> Option<bool> {
        self.inner
            .sessions
            .lock()
            .get(session_id)?
            .history_boundary
            .matches(boundary)
    }

    /// Fill an unknown restored slot. A Clear or newer marker received during
    /// the lookup always wins over the store read.
    pub fn restore_observed_rollover_boundary(
        &self,
        session_id: &str,
        committed: Option<u64>,
        boundary: u64,
    ) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return false;
        };
        session.history_boundary = session.history_boundary.or_stored(committed);
        session.history_boundary.matches(boundary) == Some(true)
    }

    /// Record the agent-reported context-window usage (ACP `usage_update`):
    /// `used` tokens of a `size`-token window. Broadcast, and persisted as the
    /// session's last reading so a dormant session still shows it after a
    /// Controller restart. Deduped — the agent re-emits identical usage several times per
    /// turn, so we only broadcast when the numbers actually move, keeping the
    /// session-list churn (and mobile bandwidth) down.
    ///
    /// [`ContextUsage`] decides which reports are observations.
    pub fn set_session_usage(&self, session_id: &str, usage: SessionUsage) {
        self.settle_context_usage(session_id, |meta| Command::Report {
            reading: reading(usage),
            context: native_context(meta).filter(|native| !native.provider_generation.is_empty()),
        });
    }

    /// Only return a reading from the same observed native context and Provider
    /// generation as the decision snapshot. Includes a real zero reading.
    pub fn verified_context_usage(&self, expected: &SessionMeta) -> Option<u64> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(&expected.id)?;
        let evidence = session.usage_evidence.as_ref()?;
        let context = native_context(expected)?;
        (evidence.context == context && native_context(&session.meta)? == context)
            .then_some(evidence.used)
    }

    /// The digest of the session's current native context from the held log
    /// tail, or `None` for an unknown session, with the durable cursor to read
    /// its opening request from when the tail no longer holds it.
    #[must_use]
    pub fn rollover_digest(&self, session_id: &str) -> Option<(Digest, Option<u64>)> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        Some((
            crate::context_rollover::digest(&session.log, session.reached_start),
            crate::context_rollover::opening_cursor(&session.log, session.reached_start),
        ))
    }

    /// Whether the renewal bounded by `before` still awaits its first answer:
    /// the newest context boundary is its marker and no agent output follows.
    #[must_use]
    pub fn renewal_pending(&self, session_id: &str, before: u64) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(session_id) else {
            return false;
        };
        for envelope in session.log.iter().rev() {
            let Event::Update { update } = &envelope.event else {
                continue;
            };
            match update
                .get("sessionUpdate")
                .and_then(serde_json::Value::as_str)
            {
                Some(MARKER) => {
                    return update.get("before").and_then(serde_json::Value::as_u64)
                        == Some(before);
                }
                Some("agent_message_chunk" | "agent_thought_chunk" | "tool_call") => return false,
                Some(kind) if crate::context_rollover::is_boundary_update(kind) => return false,
                _ => {}
            }
        }
        // The marker fell out of the held tail with no answer after it.
        !session.reached_start
    }

    /// Whether the current native context has received a user turn; a
    /// renewal or Clear starts a new one.
    #[must_use]
    pub fn context_has_user_message(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(super::current_context_has_user_message)
    }

    /// Drop the renewal divider into the timeline and return its sequence,
    /// the exclusive boundary of the earlier history. Unlike Clear, every
    /// earlier event stays.
    pub fn mark_context_rolled_over(
        &self,
        session_id: &str,
        before: u64,
        idle_ms: u64,
        context_used: u64,
    ) -> Option<u64> {
        let at = chrono::Utc::now().timestamp_millis();
        self.push(
            session_id,
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": MARKER,
                    "at": at,
                    "before": before,
                    "idleMs": idle_ms,
                    "contextUsed": context_used,
                }),
            },
        );
        self.last_event_seq(session_id)
    }
}

impl Hub {
    /// A parent turn end after the task's anchor, with no inference from worker
    /// exit or idleness. When the anchor or intervening history is gone, leave
    /// the observation unknown.
    pub fn parent_ended_during_wait(&self, id: &str, task_key: &str) -> Option<bool> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(id)?;
        let mut ended = false;
        let mut previous = session.log.last()?.seq.saturating_add(1);
        let mut gap = false;
        for envelope in session.log.iter().rev() {
            gap |= envelope.seq.saturating_add(1) != previous;
            previous = envelope.seq;
            match &envelope.event {
                Event::TurnEnd { stop_reason, .. } => {
                    // These are the successful native PromptResponse outcomes,
                    // excluding fabricated cancellation and failed dispatch.
                    ended |= matches!(
                        stop_reason.as_str(),
                        "EndTurn" | "MaxTokens" | "MaxTurnRequests"
                    );
                }
                Event::Update { update }
                    if crate::transcript_anchors::anchor_key(update).as_deref()
                        == Some(task_key) =>
                {
                    if update
                        .pointer("/origin/kind")
                        .and_then(serde_json::Value::as_str)
                        == Some("repaired")
                    {
                        return None;
                    }
                    return (ended || !gap).then_some(ended);
                }
                _ => {}
            }
        }
        None
    }
}

impl Hub {
    /// How long ago this Controller last appended an event to the session.
    #[must_use]
    pub fn session_idle_for(&self, session_id: &str) -> Option<std::time::Duration> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .map(|session| session.last_activity.elapsed())
    }

    /// Time since the latest observed model activity, independent of tool progress.
    #[must_use]
    pub fn session_model_idle_for(&self, session_id: &str) -> Option<std::time::Duration> {
        self.inner
            .sessions
            .lock()
            .get(session_id)?
            .last_model_activity
            .map(|at| at.elapsed())
    }

    /// Monotonic timestamp of the Controller's latest activity on `session_id`,
    /// used to bind pre-lock gateway checks against concurrent turns.
    #[must_use]
    pub fn session_last_activity(&self, session_id: &str) -> Option<std::time::Instant> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .map(|session| session.last_activity)
    }

    /// Monotonic generation for context-rollover policy changes (both global
    /// owner preferences and per-session overrides).
    #[must_use]
    pub fn rollover_policy_epoch(&self) -> u64 {
        self.inner
            .rollover_policy_epoch
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn bump_rollover_policy_epoch(&self) {
        self.inner
            .rollover_policy_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// Capture `(machine_id, configuration, last_activity)` when explicit paid
    /// `DeepSeek` keepalive is configured on `session_id`; returns `None` when
    /// keepalive is not configured.
    #[must_use]
    pub fn keepalive_probe_target(
        &self,
        session_id: &str,
    ) -> Option<(
        String,
        cowboy_provider_sdk::ConfigurationBehavior,
        std::time::Instant,
    )> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let configuration =
            configuration_behavior(&s.meta.provider, s.meta.provider_behavior.as_ref());
        if crate::managed_config::cache_protection(&configuration, &s.config_preferences)
            != Some(true)
        {
            return None;
        }
        Some((s.meta.machine_id.clone(), configuration, s.last_activity))
    }

    /// Atomically validate idle-rollover hibernation admission under the same
    /// Hub session mutex that serializes prompt submission, scheduled drafts,
    /// pause/resume, and queue draining.
    pub fn admit_idle_hibernation(
        &self,
        session_id: &str,
        min_idle: std::time::Duration,
        min_context_tokens: impl Into<Option<u64>>,
        expected_policy_epoch: u64,
        keepalive_proof: Option<&KeepaliveInactiveProof>,
    ) -> Result<(), String> {
        let sessions = self.inner.sessions.lock();
        if self.rollover_policy_epoch() != expected_policy_epoch {
            return Err(context::Refusal::PolicyChanged.to_string());
        }
        let Some(s) = sessions.get(session_id) else {
            return Err(format!("unknown session {session_id:?}"));
        };
        let idleness = idleness(s, min_idle, min_context_tokens.into(), keepalive_proof);
        context::admit_idle(busyness(s), idleness).map_err(|refusal| refusal.to_string())
    }

    /// The dispatcher already owns the next prompt. Unlike the sweep, its
    /// in-flight guard (and any later queued work) must survive hibernation.
    /// Only admit while the prompt is still in preflight, not after handoff
    /// to the worker.
    pub fn admit_dispatch_rollover_hibernation(
        &self,
        session_id: &str,
        min_idle: std::time::Duration,
        min_context_tokens: u64,
        expected_policy_epoch: u64,
        keepalive_proof: Option<&KeepaliveInactiveProof>,
    ) -> Result<(), String> {
        let sessions = self.inner.sessions.lock();
        if self.rollover_policy_epoch() != expected_policy_epoch {
            return Err(context::Refusal::PolicyChanged.to_string());
        }
        let Some(s) = sessions.get(session_id) else {
            return Err(format!("unknown session {session_id:?}"));
        };
        let idleness = idleness(s, min_idle, Some(min_context_tokens), keepalive_proof);
        context::admit_dispatch(busyness(s), idleness).map_err(|refusal| refusal.to_string())
    }
}

fn busyness(s: &super::Session) -> context::Busyness {
    context::Busyness {
        status: rule_status(s.meta.status),
        in_flight: s.in_flight,
        in_preflight: s.dispatch_pending.is_some(),
        queued: s.queue.len(),
        worker_free: s.worker_background.worker_pins() == Some(0),
        background_tasks: s.meta.background_tasks > 0,
        excluded_from_dispatch: s.meta.closing || s.meta.system,
    }
}

fn idleness(
    s: &super::Session,
    min_idle: std::time::Duration,
    min_context_tokens: Option<u64>,
    keepalive_proof: Option<&KeepaliveInactiveProof>,
) -> context::Idleness {
    let configuration = configuration_behavior(&s.meta.provider, s.meta.provider_behavior.as_ref());
    let paid = crate::managed_config::cache_protection(&configuration, &s.config_preferences)
        == Some(true);
    let proven_inactive = keepalive_proof.is_some_and(|proof| {
        s.meta.machine_id == proof.machine_id
            && configuration == proof.configuration
            && s.last_activity == proof.last_activity
    });
    context::Idleness {
        idle: s.last_activity.elapsed(),
        min_idle,
        context_tokens: (!s.meta.context_usage_stale()).then_some(s.meta.context_used),
        min_context_tokens,
        kept_alive: paid && !proven_inactive,
    }
}

/// Whether a restored exited session was durably marked hibernated (surviving Clear)
/// or ended with a hibernated lifecycle event.
pub(super) fn restored_hibernated(
    hub: &Hub,
    id: &str,
    status: super::Status,
    log: &[Envelope],
) -> bool {
    let key = format!("{}{id}", super::settings_keys::SESSION_HIBERNATED_PREFIX);
    status == super::Status::Exited
        && (hub.setting(&key).and_then(|v| v.as_bool()) == Some(true)
            || log.iter().rev().find_map(|env| match &env.event {
                Event::Lifecycle { status, detail } => Some((*status, detail.as_deref())),
                _ => None,
            }) == Some((super::Status::Exited, Some("hibernated"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Status;
    use crate::core::runtime_reconciliation_tests::restored_busy;

    #[test]
    fn rollover_hibernation_without_a_context_floor_still_requires_idle_admission() {
        let hub = Hub::new();
        let id = "delegated";
        hub.restore_reconciling_runtime(vec![restored_busy(id)]);
        let idle = std::time::Duration::from_mins(30);
        let epoch = hub.rollover_policy_epoch();
        let admit = |floor| hub.admit_idle_hibernation(id, idle, floor, epoch, None);
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(id).unwrap();
            s.meta.status = Status::Running;
            s.in_flight = false;
            s.last_activity = std::time::Instant::now() - std::time::Duration::from_mins(31);
            // A live worker that reported no background work.
            s.reset_worker_background(true);
            s.meta.context_used = 10_000;
            s.meta.usage = Some(crate::agent_model::SessionUsage {
                used: 10_000,
                size: 100_000,
                raw: serde_json::Value::Null,
                observed_at_ms: 1,
                compacted_at_ms: Some(2),
            });
        }
        assert!(admit(Some(80_000)).is_err());
        assert!(
            admit(Some(0)).is_err(),
            "ordinary hibernation still refuses stale usage"
        );
        assert!(admit(None).is_ok());
        hub.set_background_tasks(id, 1);
        assert!(admit(None).is_err());
        hub.set_background_tasks(id, 0);
        hub.set_status(id, Status::Busy, None);
        assert!(admit(None).is_err());
        hub.set_status(id, Status::Running, None);
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(id).unwrap();
            s.last_activity = std::time::Instant::now() - std::time::Duration::from_mins(29);
        }
        assert!(admit(None).is_err());
    }

    #[test]
    fn dispatch_rollover_hibernation_requires_owned_idle_preflight_not_an_active_turn() {
        let hub = Hub::new();
        let id = "parent";
        hub.restore_reconciling_runtime(vec![restored_busy(id)]);
        let idle = std::time::Duration::from_mins(60);
        let epoch = hub.rollover_policy_epoch();
        let admit = || hub.admit_dispatch_rollover_hibernation(id, idle, 80_000, epoch, None);
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(id).unwrap();
            s.meta.status = Status::Running;
            s.in_flight = true;
            s.dispatch_pending = Some(s.in_flight_epoch);
            s.last_activity = std::time::Instant::now() - idle - std::time::Duration::from_secs(1);
            s.reset_worker_background(true);
            s.meta.context_used = 100_000;
            s.meta.usage = None;
        }
        hub.submit(
            id,
            "next queued prompt".into(),
            vec![],
            Some("next".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(
            admit().is_ok(),
            "a later queued prompt does not own this worker"
        );
        assert!(
            hub.admit_idle_hibernation(id, idle, 80_000, epoch, None)
                .is_err()
        );
        hub.set_background_tasks(id, 1);
        assert!(admit().is_err());
        hub.set_background_tasks(id, 0);
        hub.set_status(id, Status::Busy, None);
        assert!(admit().is_err());
        hub.set_status(id, Status::Running, None);
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(id).unwrap();
            s.meta.closing = true;
        }
        assert!(admit().is_err());
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(id).unwrap();
            s.meta.closing = false;
            s.dispatch_pending = None;
        }
        assert!(
            admit().is_err(),
            "the in-flight prompt already reached its worker"
        );
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(id).unwrap();
            s.dispatch_pending = Some(s.in_flight_epoch);
            s.in_flight = true;
        }
        hub.bump_rollover_policy_epoch();
        assert!(admit().is_err(), "the policy snapshot is stale");
    }

    #[test]
    fn committed_boundary_outlives_hot_tail_and_a_clear_fences_durable_lookup() {
        let hub = Hub::new();
        let mut restored = restored_busy("session");
        restored.reached_start = false;
        hub.restore_reconciling_runtime(vec![restored]);
        assert_eq!(hub.observes_rollover_boundary("session", 12), None);
        assert!(hub.restore_observed_rollover_boundary("session", Some(12), 12));
        assert_eq!(hub.observes_rollover_boundary("session", 13), Some(false));
        hub.mark_context_rolled_over("session", 13, 1, 2).unwrap();
        hub.inner
            .sessions
            .lock()
            .get_mut("session")
            .unwrap()
            .log
            .clear();
        assert_eq!(hub.observes_rollover_boundary("session", 13), Some(true));
        hub.clear_transcript("session");
        assert!(!hub.restore_observed_rollover_boundary("session", Some(13), 13));
        assert_eq!(hub.observes_rollover_boundary("session", 13), Some(false));
    }
}

#[cfg(test)]
#[test]
fn history_boundary_and_renewal_pending_recognize_agent_switched() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![
        crate::core::runtime_reconciliation_tests::restored_busy("switched"),
    ]);
    let marker = Event::Update {
        update: serde_json::json!({"sessionUpdate":crate::context_rollover::AGENT_SWITCH_UPDATE,"resumesNative":true}),
    };
    assert!(matches!(
        HistoryBoundary::from_event(&marker),
        Some(HistoryBoundary::Known(None))
    ));
    hub.mark_context_rolled_over("switched", 13, 1, 2);
    hub.push("switched", marker);
    assert!(!hub.renewal_pending("switched", 13));
}
