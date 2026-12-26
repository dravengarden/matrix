//! Renew an idle session's agent context before a prompt reaches it, once the
//! Provider prompt cache has expired. See [`crate::context_rollover`].
//!
//! Renewal only ever replaces a dormant session's context: no worker exists
//! to race, the native id is forgotten under the Supervisor lifecycle lock
//! that every wake path holds, and the prompt continues its own dispatch.
//! A live worker idle past its cache is hibernated first (atomically refused
//! by its Machine if work started), so its next prompt takes the same path.
//! The marker is the commit point: the Supervisor attaches the renewal
//! preamble to whatever prompt first reaches the fresh context
//! ([`crate::session_context::renewal_preamble`]), so no prompt identity has
//! to be bound in advance.
use super::*;
pub mod home;
use crate::context_rollover::{Policy, Rollover};
use crate::logs::wait_cache::{self, Fields};
use crate::store::eval_facts::capture::{
    self,
    observations::{SessionContext, cache_event},
};

/// Prompts after at least this much idle are measured, renewed or not, so a
/// renewal's first turn can be compared with ordinary cold resumes.
const MEASURED_IDLE: std::time::Duration = std::time::Duration::from_mins(5);
/// Bound on prompts awaiting their first-turn measurement.
const MAX_PENDING: usize = 1_024;
/// How often live workers idle past their cache are hibernated. A 1-minute
/// cadence releases idle workers without hibernating warm sessions prematurely.
const HIBERNATE_PASS: std::time::Duration = std::time::Duration::from_mins(1);
/// Close the gap between expiry and the sweep on the prompt's own dispatch
/// path, without letting a slow Machine hold its dispatch indefinitely.
const DISPATCH_HIBERNATE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
/// Minimum idle worker retention after a delegated executor's watch closes.
/// Large, current contexts retain the worker through the Provider cache window.
const DELEGATED_IDLE_HIBERNATE: std::time::Duration = std::time::Duration::from_mins(30);

fn override_key(id: &str) -> String {
    format!(
        "{}{id}",
        crate::core::settings_keys::SESSION_CONTEXT_ROLLOVER_PREFIX
    )
}

fn session_override(hub: &Hub, id: &str) -> Option<bool> {
    hub.setting(&override_key(id))
        .and_then(|value| value.as_bool())
}

fn session_restricted(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    state.hub.session_fork(&meta.id).is_some()
}

/// Shared reader/writer fence serializing global & per-session rollover
/// policy mutations against the hibernation sweep's post-RPC read-through-enqueue.
pub(crate) fn policy_lock() -> &'static tokio::sync::RwLock<()> {
    static LOCK: std::sync::LazyLock<tokio::sync::RwLock<()>> =
        std::sync::LazyLock::new(|| tokio::sync::RwLock::new(()));
    &LOCK
}

/// A continuation keeps the source's explicit choice, except an enabling
/// override on a restricted source or target is never inherited.
pub fn inherit(state: &AppState, source: &str, target: &str) {
    let Some(enabled) = session_override(&state.hub, source) else {
        return;
    };
    if enabled {
        let source_restricted = state
            .hub
            .session_info(source)
            .is_some_and(|info| session_restricted(state, &info.meta));
        let target_restricted = state
            .hub
            .session_info(target)
            .is_some_and(|info| session_restricted(state, &info.meta));
        if source_restricted || target_restricted {
            return;
        }
    }
    state
        .hub
        .set_setting(override_key(target), serde_json::Value::Bool(enabled));
    state.hub.bump_rollover_policy_epoch();
}

/// The effective policy, or `None` when the owner's preferences cannot be
/// read: an unknown choice is never taken as consent.
pub(crate) async fn effective_policy(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Option<Policy> {
    policy(state, meta).await
}

async fn policy_with_raw(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Option<(Policy, Option<serde_json::Value>)> {
    let preferences = match (meta.owner_user_id.as_deref(), state.store.as_ref()) {
        (Some(owner), Some(store)) => store
            .preferences(owner, crate::context_rollover::PREFERENCE_SCOPE)
            .await
            .ok()?
            .map(|preferences| preferences.values),
        _ => None,
    };
    let resolved = crate::context_rollover::policy(
        preferences.as_ref(),
        session_override(&state.hub, &meta.id),
        &meta.provider,
    );
    Some((resolved, preferences))
}

async fn policy(state: &AppState, meta: &crate::core::SessionMeta) -> Option<Policy> {
    policy_with_raw(state, meta).await.map(|(policy, _)| policy)
}

/// Shared gate for renewal and hibernation: an ordinary, resumable session
/// with no background work. A native fork keeps inherited history only in its
/// native thread, so it is never renewed.
pub(crate) fn is_ordinary_session(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    ordinary(state, meta)
}

fn ordinary(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    ineligible_reason(state, meta).is_none()
}

/// The first condition that keeps a session from renewal or idle
/// hibernation, so a `not_eligible` decision names its cause. Unknown worker
/// pins (a source that cannot prove its work ended) stay distinct from known
/// pinned work: only the former can block an idle session indefinitely.
fn ineligible_reason(state: &AppState, meta: &crate::core::SessionMeta) -> Option<&'static str> {
    // An exited session has no worker whose pins could matter.
    let pins = (meta.status != Status::Exited).then(|| state.hub.worker_pins(&meta.id));
    if meta.system {
        Some("system")
    } else if meta.closing {
        Some("closing")
    } else if meta.agent_session_id.is_none() {
        Some("no_native_session")
    } else if pins == Some(None) {
        Some("worker_pins_unknown")
    } else if pins.is_some_and(|pins| pins != Some(0)) {
        Some("worker_pinned")
    } else if meta.background_tasks > 0 {
        Some("background_tasks")
    } else if state.hub.is_managed_child(&meta.id) {
        Some("managed_child")
    } else if state.hub.session_fork(&meta.id).is_some() {
        Some("fork")
    } else {
        None
    }
}

struct Pending {
    cmid: String,
    /// The measured prompt's own echo was seen; only then does a turn end
    /// belong to it.
    armed: bool,
    provider: String,
    renewed: bool,
    idle_ms: u64,
    context_used: u64,
    dispatched: std::time::Instant,
}

static PENDING: std::sync::LazyLock<parking_lot::Mutex<HashMap<String, Pending>>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(HashMap::new()));

fn measure(
    meta: &crate::core::SessionMeta,
    cmid: &str,
    policy: Option<&Policy>,
    idle_ms: u64,
    outcome: &str,
) {
    if capture::enabled() {
        cache_event(
            SessionContext::from_meta(meta),
            "rollover_decision",
            Some(cmid),
            outcome,
            Some(meta.context_used),
            Some(idle_ms),
        );
    }
    tracing::info!(
        target: "cowboy::evidence",
        event_name = signal_codes::SignalCode::CowboyContextRolloverDecision.as_str(),
        session = %meta.id,
        provider = %meta.provider,
        outcome,
        idle_ms,
        context_used = meta.context_used,
        threshold_ms = policy
            .and_then(|policy| policy.idle_minutes)
            .map_or(0, |minutes| minutes.saturating_mul(60_000)),
        min_context = policy.map_or(0, |policy| policy.min_context_tokens),
        "context renewal decision"
    );
    let mut pending = PENDING.lock();
    // A retry of the same prompt keeps its first decision.
    if pending
        .get(&meta.id)
        .is_some_and(|known| known.cmid == cmid)
    {
        return;
    }
    if pending.len() >= MAX_PENDING {
        pending.clear();
    }
    pending.insert(
        meta.id.clone(),
        Pending {
            cmid: cmid.to_owned(),
            armed: false,
            provider: meta.provider.clone(),
            renewed: outcome == "renewed",
            idle_ms,
            context_used: meta.context_used,
            dispatched: std::time::Instant::now(),
        },
    );
}

fn first_turn(hub: &Hub, session: &str, seq: u64, usage: Option<&crate::agent_model::TurnUsage>) {
    let pending = {
        let mut pending = PENDING.lock();
        if !pending.get(session).is_some_and(|known| known.armed) {
            return;
        }
        pending.remove(session)
    };
    let Some(pending) = pending else {
        return;
    };
    if capture::enabled() {
        let mut context = hub.session_info(session).map_or_else(
            || SessionContext::identified(session),
            |info| SessionContext::from_meta(&info.meta),
        );
        context.envelope.provider = Some(pending.provider.clone());
        context.envelope.turn_seq = i64::try_from(seq).ok();
        cache_event(
            context,
            "rollover_first_turn",
            Some(&seq),
            if usage.is_some() {
                "usage"
            } else {
                "usage_unknown"
            },
            usage.map(|usage| usage.input_tokens),
            Some(pending.idle_ms),
        );
    }
    tracing::info!(
        target: "cowboy::evidence",
        event_name = signal_codes::SignalCode::CowboyContextRolloverFirstTurn.as_str(),
        session,
        provider = %pending.provider,
        renewed = pending.renewed,
        idle_ms = pending.idle_ms,
        context_used = pending.context_used,
        // An adapter that reports no reconciled usage still logs the turn.
        outcome = if usage.is_some() { "usage" } else { "usage_unknown" },
        input_tokens = usage.map_or(0, |usage| usage.input_tokens),
        cached_input_tokens = usage.and_then(|usage| usage.cached_input_tokens).unwrap_or_default(),
        cache_write_tokens = usage.and_then(|usage| usage.cache_write_tokens).unwrap_or_default(),
        uncached_input_tokens = usage.and_then(|usage| usage.uncached_input_tokens).unwrap_or_default(),
        output_tokens = usage.map_or(0, |usage| usage.output_tokens),
        duration_ms = pending.dispatched.elapsed().as_secs_f64() * 1000.0,
        "first turn after an idle prompt"
    );
}

/// Bound on concurrent gateway keepalive probes during one hibernation sweep.
const HIBERNATE_SWEEP_CONCURRENCY: usize = 4;

enum KeepaliveHandoffCheck {
    NotConfigured,
    Inactive(crate::supervisor::KeepaliveRuntimeProof),
    ActiveOrUnavailable,
}

fn keepalive_status_is_inactive(status: &serde_json::Value) -> bool {
    status.get("state").and_then(serde_json::Value::as_str) == Some("inactive")
}

/// Fail-closed check for two-stage keepalive -> idle-renewal handoff: binds
/// the host-layer hibernation-epoch capability check, the gateway
/// `provider-cache-status` RPC, and the subsequent hibernation command to the
/// exact authenticated Machine connection token attached to the runtime.
async fn verify_keepalive_handoff(state: &AppState, session_id: &str) -> KeepaliveHandoffCheck {
    let probe = match state.supervisor.capture_keepalive_probe(session_id) {
        Ok(Some(probe)) => probe,
        Ok(None) => return KeepaliveHandoffCheck::NotConfigured,
        Err(_) => return KeepaliveHandoffCheck::ActiveOrUnavailable,
    };
    if !state
        .machine_control
        .connection_supports_hibernation_epoch(probe.connection())
    {
        tracing::debug!(
            session = %session_id,
            machine = %probe.machine_id(),
            "skipping keepalive handoff: Machine predates epoch-bound hibernation"
        );
        return KeepaliveHandoffCheck::ActiveOrUnavailable;
    }
    match state
        .machine_control
        .adapter_request_on_connection(
            probe.connection(),
            "provider-cache-status",
            serde_json::json!({
                "configuration": probe.configuration(),
                "sessionId": session_id,
            }),
        )
        .await
    {
        Ok(status) if keepalive_status_is_inactive(&status) => {
            if state
                .machine_control
                .connection_supports_hibernation_epoch(probe.connection())
            {
                KeepaliveHandoffCheck::Inactive(probe)
            } else {
                KeepaliveHandoffCheck::ActiveOrUnavailable
            }
        }
        Ok(_) => KeepaliveHandoffCheck::ActiveOrUnavailable,
        Err(error) => {
            tracing::debug!(
                session = %session_id,
                machine = %probe.machine_id(),
                %error,
                "skipping idle hibernation: could not verify keepalive inactive state"
            );
            KeepaliveHandoffCheck::ActiveOrUnavailable
        }
    }
}

/// The dispatch guard stays owned by the caller across this wait. The
/// lifecycle lock and policy/connection fences cover admission and enqueue,
/// not the asynchronous Machine hibernation acknowledgement.
async fn hibernate_before_dispatch(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    policy: &Policy,
    policy_epoch: u64,
    idle_ms: u64,
) -> bool {
    let mut events = state.hub.subscribe();
    let mut shutdown = state.shutdown.clone();
    let wait = async {
        let keepalive_proof = match verify_keepalive_handoff(state, &meta.id).await {
            KeepaliveHandoffCheck::NotConfigured => None,
            KeepaliveHandoffCheck::Inactive(proof) => Some(proof),
            KeepaliveHandoffCheck::ActiveOrUnavailable => return false,
        };
        {
            let _policy_read = policy_lock().read().await;
            let _reg_guard = if let Some(proof) = keepalive_proof.as_ref() {
                Some(
                    super::super::machine_handshake::machine_registration_lock(proof.machine_id())
                        .await,
                )
            } else {
                None
            };
            if !state.hub.session_info(&meta.id).is_some_and(|info| {
                info.meta.agent_session_id == meta.agent_session_id && ordinary(state, &info.meta)
            }) {
                return false;
            }
            let result = state.supervisor.hibernate_idle_session_for_dispatch(
                &meta.id,
                std::time::Duration::from_mins(policy.idle_minutes.unwrap_or_default()),
                policy.min_context_tokens,
                policy_epoch,
                keepalive_proof.as_ref(),
                |connection| {
                    state
                        .machine_control
                        .connection_supports_hibernation_epoch(connection)
                },
            );
            record_hibernation(meta, result.is_ok(), idle_ms);
            tracing::info!(
                target: "cowboy::evidence",
                event_name = signal_codes::SignalCode::CowboyContextRolloverHibernate.as_str(),
                session = %meta.id,
                provider = %meta.provider,
                trigger = "before_dispatch",
                outcome = if result.is_ok() { "requested" } else { "refused" },
                keepalive_handoff = keepalive_proof.is_some(),
                idle_ms,
                context_used = meta.context_used,
                "hibernating an idle worker before dispatch"
            );
            if result.is_err() {
                return false;
            }
        }
        // The acknowledgement can retire the command without publishing
        // another Hub event after the Exited snapshot. Poll that predicate
        // too, and subscribe before sending so a fast exit cannot be missed.
        loop {
            if state.supervisor.is_dormant_for_renewal(&meta.id) {
                return true;
            }
            if !state
                .runtime_router
                .runtime(&meta.machine_id)
                .is_some_and(|runtime| runtime.hibernation_pending(&meta.id))
            {
                // A rejected command has no more acknowledgement to wait
                // for. The ACK may also have arrived between the two
                // predicates, so recheck dormancy before treating it as refusal.
                return state.supervisor.is_dormant_for_renewal(&meta.id);
            }
            tokio::select! {
                _ = events.recv() => {}
                () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
            }
        }
    };
    tokio::select! {
        outcome = tokio::time::timeout(DISPATCH_HIBERNATE_WAIT, wait) => outcome.unwrap_or(false),
        _ = shutdown.wait_for(|stopping| *stopping) => false,
    }
}

async fn dormant_meta_for_dispatch(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    policy: &Policy,
    policy_epoch: u64,
    idle_ms: u64,
) -> Result<crate::core::SessionMeta, &'static str> {
    if meta.status == Status::Running && state.supervisor.has_live_worker(&meta.id) {
        if !hibernate_before_dispatch(state, meta, policy, policy_epoch, idle_ms).await {
            return Err("live_worker");
        }
        let info = state.hub.session_info(&meta.id).ok_or("raced")?;
        if !ordinary(state, &info.meta)
            || info.meta.agent_session_id != meta.agent_session_id
            || state.hub.rollover_policy_epoch() != policy_epoch
            || info.meta.context_usage_stale()
            || info.meta.context_used < policy.min_context_tokens
        {
            return Err("raced");
        }
        Ok(info.meta)
    } else if meta.status == Status::Exited && state.supervisor.is_dormant_for_renewal(&meta.id) {
        Ok(meta.clone())
    } else {
        Err("live_worker")
    }
}

async fn hibernation_thresholds(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Option<(std::time::Duration, Option<u64>)> {
    if state.hub.is_delegated_executor(&meta.id) {
        if state.peer_watches.has_open_watch_for_target(&meta.id) {
            return None;
        }
        let resolved = policy(state, meta).await;
        let min_context = resolved
            .as_ref()
            .map_or(crate::context_rollover::DEFAULT_MIN_CONTEXT_TOKENS, |p| {
                p.min_context_tokens
            });
        let warm_minutes = resolved
            .as_ref()
            .and_then(|p| p.idle_minutes)
            .or_else(|| crate::context_rollover::recommended_idle_minutes(&meta.provider));
        if !meta.context_usage_stale()
            && meta.context_used >= min_context
            && let Some(minutes) = warm_minutes
        {
            return Some((
                std::time::Duration::from_mins(minutes).max(DELEGATED_IDLE_HIBERNATE),
                None,
            ));
        }
        return Some((DELEGATED_IDLE_HIBERNATE, None));
    }
    let policy = policy(state, meta).await?;
    let idle_minutes = policy.idle_minutes.filter(|_| policy.enabled)?;
    Some((
        std::time::Duration::from_mins(idle_minutes),
        Some(policy.min_context_tokens),
    ))
}

fn hibernation_due(
    info: &crate::core::SessionInfo,
    idle: std::time::Duration,
    (min_idle, min_context_tokens): (std::time::Duration, Option<u64>),
) -> bool {
    idle >= min_idle
        && info.queue_count == 0
        && min_context_tokens
            .is_none_or(|min| !info.meta.context_usage_stale() && info.meta.context_used >= min)
}

async fn evaluate_hibernate_candidate(state: &AppState, meta: crate::core::SessionMeta) {
    // Queued work (paused or held for editing) must stay runnable by
    // its auto-drain, which never revives a dormant session.
    if !crate::core::status_allows_sleep(&meta)
        || !ordinary(state, &meta)
        || state.hub.session_has_in_flight_prompt(&meta.id)
        || state.hub.output_is_behind(&meta.id)
        || state
            .hub
            .session_info(&meta.id)
            .is_none_or(|info| info.queue_count > 0)
        || !state.supervisor.has_live_worker(&meta.id)
    {
        return;
    }
    let Some(idle) = state.hub.session_idle_for(&meta.id) else {
        return;
    };
    // Minimum configurable idle_minutes is 1; skip active sessions before
    // touching the preference store on the 1-minute sweep.
    if idle < std::time::Duration::from_mins(1) {
        return;
    }
    let Some(initial_thresholds) = hibernation_thresholds(state, &meta).await else {
        return;
    };
    let Some(pre_info) = state.hub.session_info(&meta.id) else {
        return;
    };
    let Some(pre_idle) = state.hub.session_idle_for(&meta.id) else {
        return;
    };
    if !hibernation_due(&pre_info, pre_idle, initial_thresholds) {
        return;
    }
    let (keepalive_proof, keepalive_handoff) = match verify_keepalive_handoff(state, &meta.id).await
    {
        KeepaliveHandoffCheck::NotConfigured => (None, false),
        KeepaliveHandoffCheck::Inactive(proof) => (Some(proof), true),
        KeepaliveHandoffCheck::ActiveOrUnavailable => return,
    };
    // Hold the shared policy read guard from post-RPC policy re-read through
    // command enqueue so concurrent preference or override writes cannot race.
    let _policy_read = policy_lock().read().await;
    let policy_epoch = state.hub.rollover_policy_epoch();
    let Some(fresh_info) = state.hub.session_info(&meta.id) else {
        return;
    };
    let Some(thresholds) = hibernation_thresholds(state, &fresh_info.meta).await else {
        return;
    };
    let Some(fresh_idle) = state.hub.session_idle_for(&meta.id) else {
        return;
    };
    if !hibernation_due(&fresh_info, fresh_idle, thresholds) {
        return;
    }
    // Serialize keepalive-handoff connection validation and command enqueue
    // against Machine reconnect registration so a retired connection cannot
    // race between `machine_control.install` and `runtime_router.install_if`.
    let _reg_guard = if let Some(proof) = keepalive_proof.as_ref() {
        Some(super::super::machine_handshake::machine_registration_lock(proof.machine_id()).await)
    } else {
        None
    };
    let (min_idle, min_context_tokens) = thresholds;
    let admit = || {
        state.supervisor.hibernate_idle_session(
            &meta.id,
            min_idle,
            min_context_tokens,
            policy_epoch,
            keepalive_proof.as_ref(),
            |connection| {
                state
                    .machine_control
                    .connection_supports_hibernation_epoch(connection)
            },
        )
    };
    let result = if min_context_tokens.is_none() {
        let Some(result) = state
            .peer_watches
            .without_open_watch_for_target(&meta.id, admit)
        else {
            return;
        };
        result
    } else {
        admit()
    };
    record_hibernation(
        &fresh_info.meta,
        result.is_ok(),
        u64::try_from(fresh_idle.as_millis()).unwrap_or(u64::MAX),
    );
    tracing::info!(
        target: "cowboy::evidence",
        event_name = signal_codes::SignalCode::CowboyContextRolloverHibernate.as_str(),
        session = %meta.id,
        provider = %meta.provider,
        outcome = if result.is_ok() { "requested" } else { "refused" },
        keepalive_handoff,
        idle_ms = u64::try_from(fresh_idle.as_millis()).unwrap_or(u64::MAX),
        context_used = fresh_info.meta.context_used,
        "hibernating an idle worker"
    );
}

fn record_hibernation(meta: &crate::core::SessionMeta, requested: bool, idle_ms: u64) {
    if capture::enabled() {
        cache_event(
            SessionContext::from_meta(meta),
            "rollover_hibernate",
            None::<&str>,
            if requested { "requested" } else { "refused" },
            Some(meta.context_used),
            Some(idle_ms),
        );
    }
}

/// Hibernate live workers whose cache has expired under their policy, so the
/// next prompt renews a dormant session. Bounded concurrency ensures one slow
/// gateway RPC never delays unrelated sessions.
async fn hibernate_expired(state: &AppState) {
    use futures::StreamExt as _;
    let sessions = state.hub.session_list();
    futures::stream::iter(sessions)
        .for_each_concurrent(HIBERNATE_SWEEP_CONCURRENCY, |meta| {
            evaluate_hibernate_candidate(state, meta)
        })
        .await;
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Record the first turn after a measured prompt (what the resume or renewal
/// actually cost) and run the periodic hibernation sweep on an independent
/// abort-on-drop task so gateway RPC timeouts never lag turn-event observation
/// and server shutdown cancels in-flight sweeps cleanly.
pub async fn observe(state: Arc<AppState>) {
    let _wait_guard = AbortOnDrop(tokio::spawn(
        super::super::background_tasks::wait_observation::observe(Arc::clone(&state)),
    ));
    let sweep_state = Arc::clone(&state);
    let _sweep_guard = AbortOnDrop(tokio::spawn(async move {
        let mut pass = tokio::time::interval(HIBERNATE_PASS);
        pass.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            pass.tick().await;
            hibernate_expired(&sweep_state).await;
        }
    }));
    let mut events = state.hub.subscribe();
    loop {
        let frame = events.recv().await;
        let frame = match frame {
            Ok(frame) => frame,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        let crate::core::Outbound::Event { envelope } = frame.outbound() else {
            continue;
        };
        match &envelope.event {
            crate::core::Event::TurnEnd { usage, .. } => {
                first_turn(
                    &state.hub,
                    &envelope.session_id,
                    envelope.seq,
                    usage.as_ref(),
                );
            }
            crate::core::Event::Update { .. } => {
                if let Some(cmid) = envelope.cmid.as_deref()
                    && let Some(known) = PENDING.lock().get_mut(&envelope.session_id)
                    && known.cmid == cmid
                {
                    known.armed = true;
                }
            }
            _ => {}
        }
    }
}

fn is_command_or_compaction(_text: &str, content: &[serde_json::Value]) -> bool {
    crate::session_context::is_command_blocks(content)
        || crate::wrap_up::is_compaction_prompt_blocks(content)
}

/// A Controller completion notice delivered to the session that started the
/// work: a peer session's turn it prompted (`session-notice:`, not the
/// advisory reminders), a managed call, a background command, a durable
/// subagent or a workflow it started. Swarm wakeups coordinate participants
/// rather than report work this session started, so they stay excluded. The
/// row must come from a Cowboy producer; another origin reusing the id
/// namespace is judged as that origin.
fn is_completion_notice(
    cmid: &str,
    dispatch_origin: &crate::prompt_origin::DeliveryOrigin,
) -> bool {
    if !matches!(
        dispatch_origin,
        crate::prompt_origin::DeliveryOrigin::Cowboy { .. }
    ) {
        return false;
    }
    match crate::agent_model::NoticeKind::from_cmid(cmid) {
        Some(crate::agent_model::NoticeKind::Swarm) => false,
        Some(crate::agent_model::NoticeKind::Peer) => {
            !crate::agent_model::is_peer_reminder_cmid(cmid)
        }
        Some(_) => true,
        None => {
            cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
                && !crate::agent_model::is_peer_reminder_cmid(cmid)
        }
    }
}

/// Prompts eligible for idle context renewal: direct owner prompts,
/// scheduled drafts with verified Owner authorship (`origin == Some(Owner)` and
/// `trigger == Cowboy("schedule_owner")`), and completion notices
/// ([`is_completion_notice`]) waking a dormant session, which would otherwise
/// resume its whole context into an expired Provider cache. Legacy persisted
/// `"schedule"` rows (which predate `DraftSchedule.scheduled_by`), agent
/// `ScheduleWakeup`s (`__wake__` / non-owner origin), legacy drafts with
/// unknown authorship (`origin == None`), peer reminders, swarm wakeups,
/// managed-call prompts, superagent prompts, peer prompts, and automation API
/// callers stay excluded.
fn allows_rollover(
    origin: Option<&crate::prompt_origin::DeliveryOrigin>,
    trigger: &crate::prompt_origin::DeliveryOrigin,
    dispatch_origin: &crate::prompt_origin::DeliveryOrigin,
    cmid: &str,
) -> bool {
    if cmid.starts_with(crate::agent_model::WAKEUP_PREFIX) {
        return false;
    }
    if crate::agent_model::is_runtime_ledger_notice_cmid(cmid)
        || cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
    {
        return is_completion_notice(cmid, dispatch_origin);
    }
    if dispatch_origin.is_owner() {
        return true;
    }
    origin.is_some_and(crate::prompt_origin::DeliveryOrigin::is_owner)
        && matches!(
            trigger,
            crate::prompt_origin::DeliveryOrigin::Cowboy { source } if source == "schedule_owner"
        )
}

fn context_usage_gate(
    meta: &crate::core::SessionMeta,
    policy: &Policy,
) -> Result<(), &'static str> {
    if (meta.context_used == 0 || meta.context_usage_stale()) && meta.agent_session_id.is_some() {
        // No current usage reading for a context that will be resumed (none
        // yet, or only the one a compaction made history): report it apart
        // from a measured small context, since its resume may be large.
        Err("usage_unknown")
    } else if meta.context_used < policy.min_context_tokens {
        Err("small_context")
    } else {
        Ok(())
    }
}

/// Renew the context if this prompt reaches a dormant session after its
/// Provider cache expired. Never fails the prompt: anything short of a
/// recorded, atomic renewal leaves the session to resume its old context.
/// Eligible prompts (owner prompts and completion notices) after
/// [`MEASURED_IDLE`] and every renewal log their decision.
#[allow(clippy::too_many_arguments)]
pub async fn before_dispatch(
    state: &AppState,
    id: &str,
    text: &str,
    content: &[serde_json::Value],
    cmid: Option<&str>,
    origin: Option<&crate::prompt_origin::DeliveryOrigin>,
    trigger: &crate::prompt_origin::DeliveryOrigin,
    dispatch_origin: &crate::prompt_origin::DeliveryOrigin,
) {
    // A directly dispatched owner prompt may never appear in the queue;
    // release any held peer completions now rather than waiting for its echo.
    if dispatch_origin.is_owner() {
        super::super::peer_notices::in_ledger::flush_for_sender(state, id);
    }
    let Some(cmid) = cmid else {
        return;
    };
    if !allows_rollover(origin, trigger, dispatch_origin, cmid) {
        return;
    }
    if is_command_or_compaction(text, content) {
        return;
    }
    let Some(mut meta) = state.hub.session_info(id).map(|info| info.meta) else {
        return;
    };
    // Serializes with context edits, which take the same lock.
    let lock = write_lock(id);
    let _write = lock.lock().await;
    let Ok(context) = crate::session_context::read(&state.hub, id) else {
        return observe_context_unavailable(&meta, cmid);
    };
    let idle = state.hub.session_idle_for(id).unwrap_or_default();
    let idle_ms = u64::try_from(idle.as_millis()).unwrap_or(u64::MAX);
    let measured = idle >= MEASURED_IDLE;
    let policy_epoch = state.hub.rollover_policy_epoch();
    let resolved = policy_with_raw(state, &meta).await;
    let policy = resolved.as_ref().map(|(p, _)| p.clone());
    let raw_preferences = resolved.and_then(|(_, raw)| raw);
    let verified = state.hub.verified_context_usage(&meta);
    let observe = |meta: &crate::core::SessionMeta, outcome: &'static str| {
        let (shadow, shadow_threshold_ms) = evaluate_shadow_decision(
            state,
            meta,
            outcome,
            policy.as_ref(),
            raw_preferences.as_ref(),
            idle,
            verified,
        );
        observe_decision(
            meta,
            cmid,
            outcome,
            shadow,
            policy.as_ref(),
            shadow_threshold_ms,
            verified,
            Some(idle_ms),
            ineligible_reason(state, meta).filter(|_| outcome == "not_eligible"),
        );
    };
    let skip = |meta: &crate::core::SessionMeta, outcome: &'static str| {
        if measured {
            measure(meta, cmid, policy.as_ref(), idle_ms, outcome);
            observe(meta, outcome);
        }
    };
    let Some(policy) = policy.as_ref() else {
        return skip(&meta, "preferences_unavailable");
    };
    if policy.idle_minutes.is_none() {
        return skip(&meta, "no_preset");
    }
    if !policy.enabled {
        return skip(&meta, "disabled");
    }
    if !policy.due(idle, u64::MAX) {
        return skip(&meta, "cache_warm");
    }
    if let Err(reason) = context_usage_gate(&meta, policy) {
        return skip(&meta, reason);
    }
    // The notice can arrive immediately after ledger settlement, ahead of
    // the task observer's next poll. Check the actual remaining work.
    if crate::agent_model::is_runtime_ledger_notice_cmid(cmid)
        && meta.background_tasks > 0
        && let Some(refreshed) =
            crate::server::session_tasks::refresh_session_projection(state, id).await
    {
        // The async projection must not admit a changed context or policy.
        if refreshed.agent_session_id != meta.agent_session_id
            || context_usage_gate(&refreshed, policy).is_err()
            || state
                .hub
                .session_idle_for(id)
                .is_none_or(|idle| !policy.due(idle, refreshed.context_used))
            || state.hub.rollover_policy_epoch() != policy_epoch
        {
            return skip(&meta, "raced");
        }
        meta = refreshed;
    }
    if !ordinary(state, &meta) {
        return skip(&meta, "not_eligible");
    }
    if crate::session_context::pending(&state.hub, id) {
        return skip(&meta, "context_pending");
    }
    let Some(agent_session_id) = meta.agent_session_id.as_deref() else {
        return skip(&meta, "no_history");
    };
    let commit_meta =
        match dormant_meta_for_dispatch(state, &meta, policy, policy_epoch, idle_ms).await {
            Ok(meta) => meta,
            Err(reason) => return skip(&meta, reason),
        };
    let Some(last) = state.hub.last_event_seq(id) else {
        return skip(&meta, "no_history");
    };
    match commit_rollover(
        state,
        &commit_meta,
        context,
        agent_session_id,
        last.saturating_add(1),
        idle_ms,
    )
    .await
    {
        Ok((rollover, opening)) => {
            // Every renewal is evidence, whatever its idle time.
            measure(&meta, cmid, Some(policy), idle_ms, "renewed");
            observe(&meta, "renewed");
            measure_digest(&meta, &rollover, opening);
        }
        Err(reason) => skip(&meta, reason),
    }
}

async fn commit_rollover(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    mut context: crate::session_context::Context,
    agent_session_id: &str,
    before: u64,
    idle_ms: u64,
) -> Result<(Rollover, &'static str), &'static str> {
    let id = &meta.id;
    let (digest, opening) = digest(state, id).await;
    let rollover = Rollover {
        before,
        idle_ms,
        context_used: meta.context_used,
        digest,
    };
    context.rollover = Some(rollover.clone());
    // Inert until the marker below names the same boundary.
    if let Err(error) = save(state, id, &context).await {
        tracing::warn!(session = id, %error, "context renewal not recorded; resuming the old context");
        return Err("record_failed");
    }
    // The marker and the forgotten native id are published together under
    // the lifecycle lock, so no wake can launch between them.
    if !state.supervisor.forget_dormant_context(
        id,
        agent_session_id,
        (before, idle_ms, meta.context_used),
    ) {
        // A worker started meanwhile and keeps its context.
        return Err("raced");
    }
    // Only a successful context renewal retires the legacy delivery and
    // its admission marker. The normal renewal digest/preamble is unchanged.
    state.hub.retire_sol_delegation_context(id);
    tracing::info!(
        session = id,
        idle_ms,
        context_used = meta.context_used,
        "renewing agent context after the Provider prompt cache expired"
    );
    Ok((rollover, opening))
}

/// Compare only the token gate. Passing it says nothing about dormancy,
/// permissions, policy or a lifecycle race. No dispatch reads these fields.
fn shadow_gate(used: Option<u64>, min: Option<u64>) -> &'static str {
    match used.zip(min) {
        Some((used, min)) if used >= min => "passes",
        Some(_) => "small_context",
        None => "usage_unknown",
    }
}

/// Evaluate observational shadow outcome without mutating dispatch behavior.
/// When a Provider has no active preset (`no_preset`) and has not been
/// explicitly disabled by owner/session settings, evaluates its empirical
/// shadow candidate threshold (e.g. Codex 240m, DeepSeek 360m). Providers with
/// active built-in defaults (`claude-code`, `antigravity`) or no candidate
/// preset (`grok`) remain `no_preset` in shadow.
/// Pure candidate-threshold decision before checking runtime dormancy/history.
/// Returns `Ok((candidate_policy, candidate_ms))` when a shadow candidate is due
/// and ready for `shadow_preflight`, or `Err((outcome, threshold_ms))` otherwise.
fn shadow_candidate_stage(
    provider: &str,
    policy: Option<&Policy>,
    raw_preferences: Option<&serde_json::Value>,
    idle: std::time::Duration,
) -> Result<(Policy, u64), (&'static str, Option<u64>)> {
    let Some(candidate_minutes) = crate::context_rollover::shadow_candidate_idle_minutes(provider)
    else {
        return Err(("no_preset", None));
    };
    let candidate_ms = candidate_minutes.saturating_mul(60_000);
    let enabled_default = raw_preferences
        .and_then(|values| values.get("enabled"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let session_opt_out = policy.is_some_and(|p| p.session_override == Some(false));
    let provider_opt_out =
        crate::context_rollover::explicit_provider_disabled(raw_preferences, provider);
    if !enabled_default || session_opt_out || provider_opt_out {
        return Err(("disabled", Some(candidate_ms)));
    }
    let candidate_policy = Policy {
        enabled: true,
        session_override: policy.and_then(|p| p.session_override),
        idle_minutes: Some(candidate_minutes),
        min_context_tokens: policy
            .map_or(crate::context_rollover::DEFAULT_MIN_CONTEXT_TOKENS, |p| {
                p.min_context_tokens
            }),
    };
    if !candidate_policy.due(idle, u64::MAX) {
        return Err(("cache_warm", Some(candidate_ms)));
    }
    Ok((candidate_policy, candidate_ms))
}

fn evaluate_shadow_decision(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    outcome: &'static str,
    policy: Option<&Policy>,
    raw_preferences: Option<&serde_json::Value>,
    idle: std::time::Duration,
    verified: Option<u64>,
) -> (&'static str, Option<u64>) {
    if outcome == "usage_unknown" {
        return (
            shadow_preflight(state, meta, policy, verified),
            policy
                .and_then(|p| p.idle_minutes)
                .map(|minutes| minutes.saturating_mul(60_000)),
        );
    }
    if outcome != "no_preset" {
        return (outcome, None);
    }
    let (candidate_policy, candidate_ms) =
        match shadow_candidate_stage(&meta.provider, policy, raw_preferences, idle) {
            Ok(ready) => ready,
            Err(early) => return early,
        };
    let current = ((meta.context_used != 0 || meta.agent_session_id.is_none())
        && !meta.context_usage_stale())
    .then_some(meta.context_used);
    (
        shadow_preflight(state, meta, Some(&candidate_policy), current.or(verified)),
        Some(candidate_ms),
    )
}

fn observe_context_unavailable(meta: &crate::core::SessionMeta, cmid: &str) {
    let outcome = "context_unavailable";
    observe_decision(meta, cmid, outcome, outcome, None, None, None, None, None);
}

#[allow(clippy::too_many_arguments)]
fn observe_decision(
    meta: &crate::core::SessionMeta,
    cmid: &str,
    outcome: &str,
    shadow_outcome: &str,
    policy: Option<&Policy>,
    shadow_threshold_ms: Option<u64>,
    verified: Option<u64>,
    idle_ms: Option<u64>,
    blocked_by: Option<&str>,
) {
    let min = policy.map(|p| p.min_context_tokens);
    let current = ((meta.context_used != 0 || meta.agent_session_id.is_none())
        && !meta.context_usage_stale())
    .then_some(meta.context_used);
    let shadow = current.or(verified);
    if capture::enabled() {
        cache_event(
            SessionContext::from_meta(meta),
            "cache_opt_decision",
            Some(cmid),
            outcome,
            shadow,
            idle_ms,
        );
    }
    let mut fields = Fields::default()
        .string("cowboy.session.id", &meta.id)
        .string("provider", wait_cache::provider(&meta.provider))
        .string("outcome", outcome)
        .string("shadow_outcome", shadow_outcome);
    if let Some(blocked_by) = blocked_by {
        fields = fields.string("blocked_by", blocked_by);
    }
    wait_cache::record(
        wait_cache::DECISION,
        &[&meta.id, cmid],
        None,
        fields
            .integer("idle_ms", idle_ms)
            .integer("current_context_used", meta.context_used)
            .integer("verified_context_used", verified)
            .boolean("current_usage_reported", meta.usage.is_some())
            .integer(
                "threshold_ms",
                policy
                    .and_then(|p| p.idle_minutes)
                    .map(|minutes| minutes.saturating_mul(60_000)),
            )
            .integer("shadow_threshold_ms", shadow_threshold_ms)
            .integer("min_context_tokens", min)
            .string("current_context_gate", shadow_gate(current, min))
            .string("shadow_context_gate", shadow_gate(shadow, min)),
    );
}

fn shadow_preflight(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    policy: Option<&Policy>,
    verified: Option<u64>,
) -> &'static str {
    let gate = shadow_gate(verified, policy.map(|p| p.min_context_tokens));
    if gate != "passes" {
        return gate;
    }
    if !ordinary(state, meta) {
        return "not_eligible";
    }
    if meta.status != Status::Exited || state.supervisor.has_live_worker(&meta.id) {
        return "live_worker";
    }
    if crate::session_context::pending(&state.hub, &meta.id) {
        return "context_pending";
    }
    if state.hub.last_event_seq(&meta.id).is_none() {
        return "no_history";
    }
    "would_pass_preflight"
}

/// What the fresh context was handed in place of its history: the preamble
/// size against the cold resume it replaced, and whether each digest part
/// was present, so a later read of the earlier context can be attributed to
/// a missing part rather than to the question.
fn measure_digest(meta: &crate::core::SessionMeta, rollover: &Rollover, opening: &'static str) {
    let id = &meta.id;
    if capture::enabled() {
        cache_event(
            SessionContext::from_meta(meta),
            "rollover_digest",
            Some(&rollover.before),
            opening,
            Some(rollover.context_used),
            None,
        );
    }
    let digest = &rollover.digest;
    tracing::info!(
        target: "cowboy::evidence",
        event_name = signal_codes::SignalCode::CowboyContextRolloverDigest.as_str(),
        session = id,
        boundary = rollover.before,
        context_used = rollover.context_used,
        preamble_bytes = crate::context_rollover::preamble_body(id, rollover).len() as u64,
        first_request = opening,
        first_request_bytes = digest.first_request.as_ref().map_or(0, |text| text.len() as u64),
        recent_requests = digest.recent_requests.len() as u64,
        recent_requests_bytes = digest.recent_requests.iter().map(|text| text.len() as u64).sum::<u64>(),
        last_reply_bytes = digest.last_reply.as_ref().map_or(0, |text| text.len() as u64),
        "context renewal digest"
    );
}

/// The held-tail digest, with the opening request read back from the
/// durable transcript when a long session trimmed it from memory. A failed
/// read only leaves that excerpt out. Also names where the opening request
/// came from: `held`, `durable`, `durable_failed` or `absent`.
async fn digest(state: &AppState, id: &str) -> (crate::context_rollover::Digest, &'static str) {
    let Some((mut digest, cursor)) = state.hub.rollover_digest(id) else {
        return (crate::context_rollover::Digest::default(), "absent");
    };
    if digest.first_request.is_some() {
        return (digest, "held");
    }
    let (Some(cursor), Some(store)) = (cursor, state.store.as_ref()) else {
        return (digest, "absent");
    };
    match store.context_opening_prompts(id, cursor).await {
        Ok(prompts) => {
            digest.first_request = crate::context_rollover::opening_request(&prompts);
            let opening = if digest.first_request.is_some() {
                "durable"
            } else {
                "absent"
            };
            (digest, opening)
        }
        Err(error) => {
            tracing::warn!(session = id, %error, "renewal digest without its opening request");
            (digest, "durable_failed")
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverrideRequest {
    /// `null` inherits the owner's default.
    enabled: Option<bool>,
}

/// Snapshot of the eligibility blockers, independent of the idle/token gates.
fn renewal_blocked_by(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    policy: &Policy,
    native_fork: bool,
    dormant: bool,
    keepalive_handoff_supported: bool,
) -> Option<&'static str> {
    if native_fork {
        Some("fork")
    } else if meta.system
        || meta.closing
        || meta.agent_session_id.is_none()
        || state.hub.is_managed_child(&meta.id)
    {
        Some("ineligible")
    } else if meta.background_tasks > 0
        || (meta.status != Status::Exited && state.hub.worker_pins(&meta.id) != Some(0))
    {
        Some("background")
    } else if policy.idle_minutes.is_none() {
        Some("no_preset")
    } else if !policy.enabled {
        Some("disabled")
    // Exited is not sufficient without proven dormancy. Epoch support is
    // required only for an explicit keepalive handoff, not ordinary workers.
    } else if !dormant
        && (meta.status != Status::Running
            || state.hub.session_has_in_flight_prompt(&meta.id)
            || !state.supervisor.has_live_worker(&meta.id)
            || state
                .runtime_router
                .runtime(&meta.machine_id)
                .is_some_and(|runtime| runtime.hibernation_pending(&meta.id))
            || (state.hub.keepalive_probe_target(&meta.id).is_some()
                && (!keepalive_handoff_supported
                    || state.supervisor.capture_keepalive_probe(&meta.id).is_err())))
    {
        Some("live_worker")
    } else {
        None
    }
}

async fn view(state: &AppState, id: &str) -> Response {
    let Some(meta) = state.hub.session_info(id).map(|info| info.meta) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    let Some(policy) = policy(state, &meta).await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "preferences unavailable").into_response();
    };
    let idle_ms = state
        .hub
        .session_idle_for(id)
        .map(|idle| u64::try_from(idle.as_millis()).unwrap_or(u64::MAX));
    let native_fork = state.hub.session_fork(&meta.id).is_some();
    let restriction = native_fork.then_some(
        "Automatic context renewal is excluded for native fork sessions because inherited history lives only in the native thread.",
    );
    let dormant = state.supervisor.is_dormant_for_renewal(&meta.id);
    let pending_work = state.hub.session_info(&meta.id).is_some_and(|info| {
        info.queue_count > 0
            || info.meta.background_tasks > 0
            || info.meta.attention.approvals > 0
            || info.meta.attention.questions > 0
            || info.meta.attention.other > 0
    });
    let keepalive_handoff_supported = state
        .machine_control
        .supports_hibernation_epoch(&meta.machine_id);
    let threshold_minutes = policy
        .idle_minutes
        .or_else(|| crate::context_rollover::recommended_idle_minutes(&meta.provider));
    let likely_cold = !meta.context_usage_stale()
        && meta.context_used >= policy.min_context_tokens
        && threshold_minutes
            .is_some_and(|minutes| idle_ms.is_some_and(|ms| ms >= minutes.saturating_mul(60_000)));
    let blocked_by = renewal_blocked_by(
        state,
        &meta,
        &policy,
        native_fork,
        dormant,
        keepalive_handoff_supported,
    );
    Json(serde_json::json!({
        "policy": policy,
        "context_used": meta.context_used,
        // A compaction left the reading as history: renewal treats it as unknown.
        "context_stale": meta.context_usage_stale(),
        "idle_ms": idle_ms,
        "due": !meta.context_usage_stale() && idle_ms.is_some_and(|idle| policy.due(std::time::Duration::from_millis(idle), meta.context_used))
            && ordinary(state, &meta),
        "dormant": dormant,
        "pending_work": pending_work,
        "keepalive_handoff_supported": keepalive_handoff_supported,
        "recommended_idle_minutes": crate::context_rollover::recommended_idle_minutes(&meta.provider),
        "policy_restricted": native_fork,
        "restriction": restriction,
        "cold_resume_estimate": {
            "threshold_minutes": threshold_minutes,
            "context_tokens": meta.context_used,
            "context_stale": meta.context_usage_stale(),
            "likely_cold": likely_cold,
        },
        "renewal_blocked_by": blocked_by,
    }))
    .into_response()
}

pub async fn get(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    view(&state, &id).await
}

pub async fn set(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<OverrideRequest>,
) -> Response {
    let Some(meta) = state.hub.session_info(&id).map(|info| info.meta) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if request.enabled == Some(true) && session_restricted(&state, &meta) {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Automatic context renewal is excluded for native fork sessions.",
        )
            .into_response();
    }
    {
        let _policy_write = policy_lock().write().await;
        state.hub.set_setting(
            override_key(&id),
            request
                .enabled
                .map_or(serde_json::Value::Null, serde_json::Value::Bool),
        );
        state.hub.bump_rollover_policy_epoch();
    }
    view(&state, &id).await
}

#[cfg(test)]
mod tests {
    use super::{
        AppState, Policy, allows_rollover, ineligible_reason, keepalive_status_is_inactive,
        ordinary, shadow_candidate_stage, shadow_gate,
    };
    use crate::agent_model::{SessionUsage, Status};
    use crate::prompt_origin::DeliveryOrigin;
    use crate::server::capability_exposure::test_support::Fixture;
    use std::sync::Arc;
    use std::time::Duration;

    async fn restore_idle_context(state: &AppState, id: &str, idle: Duration) {
        use super::super::super::peer_notices::tests as fixtures;
        let mut loaded = state
            .store
            .as_ref()
            .unwrap()
            .load_all()
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.meta.id == id)
            .unwrap();
        loaded.meta.status = Status::Exited;
        loaded.meta.agent_session_id = Some("native-session".into());
        loaded.meta.context_used = 100_000;
        loaded.meta.context_size = 200_000;
        loaded.meta.usage = Some(SessionUsage {
            used: 100_000,
            size: 200_000,
            raw: serde_json::json!({"used":100_000}),
            observed_at_ms: 1,
            compacted_at_ms: None,
        });
        loaded.last_event_at_ms =
            Some(chrono::Utc::now().timestamp_millis() - i64::try_from(idle.as_millis()).unwrap());
        fixtures::restore_loaded(&state.hub, loaded);
        assert!(state.hub.session_idle_for(id).unwrap() >= idle);
    }

    async fn idle_dispatch_fixture(
        id: &str,
        provider: &str,
    ) -> (Fixture, tokio::sync::watch::Sender<bool>) {
        use super::super::super::peer_notices::tests as fixtures;
        use crate::store::preferences::PreferenceChange;
        let mut fixture = fixtures::pinned_fixture().await;
        fixture.add(id, provider, false).await;
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        Arc::get_mut(&mut fixture.state).unwrap().shutdown = shutdown;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        store
            .approved_preferences_for_test(
                crate::server::capability_exposure::test_support::OWNER_ID,
                "test-rollover",
                &PreferenceChange {
                    scope: crate::context_rollover::PREFERENCE_SCOPE.into(),
                    expected_revision: 0,
                    changes: serde_json::json!({"idle_minutes":{(provider):1}}),
                },
            )
            .await
            .unwrap();
        restore_idle_context(state, id, Duration::from_mins(6)).await;
        state.hub.set_status(id, Status::Running, None);
        state.hub.observe_worker_background_level(id, 0, None);
        assert!(state.hub.session_idle_for(id).unwrap() >= Duration::from_mins(5));
        (fixture, stop)
    }

    async fn dormant_fixture(id: &str, provider: &str, idle_minutes: u64) -> Fixture {
        use super::super::super::peer_notices::tests as fixtures;
        let fixture = fixtures::fixture().await;
        fixture.add(id, provider, false).await;
        let state = &fixture.state;
        restore_idle_context(state, id, Duration::from_mins(idle_minutes)).await;
        state.hub.set_status(id, Status::Exited, None);
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![]);
        state.runtime_router.install("hawk".into(), runtime);
        assert!(state.supervisor.is_dormant_for_renewal(id));
        fixture
    }

    async fn dispatch_call_notice(state: &AppState, id: &str) {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        state.hub.set_dispatch_tx(tx);
        state
            .hub
            .submit_call_notice(id, "call-123", "[Matrix] Call completed".into());
        let req = rx.try_recv().expect("completion notice owns preflight");
        assert_eq!(req.cmid.as_deref(), Some("call-notice:call-123"));
        assert_eq!(req.dispatch_origin, DeliveryOrigin::cowboy("managed_call"));
        super::before_dispatch(
            state,
            id,
            &req.text,
            &req.content,
            req.cmid.as_deref(),
            req.origin.as_ref(),
            &req.trigger,
            &req.dispatch_origin,
        )
        .await;
        assert!(state.hub.session_has_in_flight_prompt(id));
    }

    #[tokio::test]
    async fn completion_notice_refreshes_settled_tasks_and_renews_in_the_same_dispatch() {
        let id = "notice-renew";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        let state = &fixture.state;
        // The ledger is empty but the observer has not yet projected the
        // just-settled managed call's disappearance from the active count.
        state
            .hub
            .project_unified_background_tasks(id, 1, 0, 0, false);
        assert_eq!(state.hub.session_info(id).unwrap().meta.background_tasks, 1);
        let before = state.hub.last_event_seq(id).unwrap() + 1;

        dispatch_call_notice(state, id).await;

        let meta = state.hub.session_info(id).unwrap().meta;
        assert_eq!(meta.background_tasks, 0);
        assert!(meta.agent_session_id.is_none());
        let rollover = crate::session_context::read(&state.hub, id)
            .unwrap()
            .rollover
            .expect("same-dispatch renewal");
        assert_eq!(rollover.context_used, 100_000);
        assert_eq!(rollover.before, before);
        assert_eq!(state.hub.observes_rollover_boundary(id, before), Some(true));
    }

    #[tokio::test]
    async fn completion_notice_refresh_keeps_other_running_background_work_ineligible() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use crate::store::background_commands::{
            AdmitBackgroundCommand, AdmitBackgroundCommandOutcome,
        };

        let id = "notice-with-active-task";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let admission = store
            .admit_background_command(AdmitBackgroundCommand {
                command_id: "still-running".into(),
                session_id: id.into(),
                owner_user_id: OWNER_ID.into(),
                provider_account_id: String::new(),
                target_machine_id: "hawk".into(),
                operation_id: "start-command".into(),
                args_hash: "digest".into(),
                expected_clear_generation: Some(0),
                command_preview: "test".into(),
                cwd: "/tasks/cowboy".into(),
                deadline_ms: now + 60_000,
                now_ms: now,
            })
            .await
            .unwrap();
        assert!(matches!(
            admission,
            AdmitBackgroundCommandOutcome::Admitted(_)
        ));
        assert!(
            store
                .mark_background_command_running("still-running", now, now + 60_000, now)
                .await
                .unwrap()
        );
        // One of two tasks just settled; the other is genuinely running.
        state
            .hub
            .project_unified_background_tasks(id, 2, 0, 0, false);
        let before = state.hub.last_event_seq(id).unwrap() + 1;

        dispatch_call_notice(state, id).await;

        let meta = state.hub.session_info(id).unwrap().meta;
        assert_eq!(meta.background_tasks, 1);
        assert_eq!(meta.agent_session_id.as_deref(), Some("native-session"));
        assert!(!super::ordinary(state, &meta));
        assert!(
            crate::session_context::read(&state.hub, id)
                .unwrap()
                .rollover
                .is_none()
        );
        assert_eq!(
            state.hub.observes_rollover_boundary(id, before),
            Some(false)
        );
    }

    fn pop_owner_prompt(state: &super::AppState, id: &str) -> crate::core::DispatchReq {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        state.hub.set_dispatch_tx(tx);
        state.hub.submit(
            id,
            "continue".into(),
            vec![],
            Some("continue".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let req = rx.try_recv().expect("idle parent owns preflight");
        assert!(state.hub.session_has_in_flight_prompt(id));
        // A follow-up must not overtake this prompt during hibernation.
        state.hub.submit(
            id,
            "later".into(),
            vec![],
            Some("later".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        req
    }

    async fn run_before_dispatch(state: &super::AppState, req: &crate::core::DispatchReq) {
        super::before_dispatch(
            state,
            &req.session_id,
            &req.text,
            &req.content,
            req.cmid.as_deref(),
            req.origin.as_ref(),
            &req.trigger,
            &req.dispatch_origin,
        )
        .await;
        assert!(state.hub.session_has_in_flight_prompt(&req.session_id));
        let queue = state
            .hub
            .queue_and_drafts(&req.session_id, |_| true)
            .unwrap()
            .0;
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].cmid.as_deref(), Some("later"));
    }

    #[tokio::test]
    async fn dispatch_rollover_hibernates_live_idle_worker_and_commits_after_ack() {
        use super::super::super::peer_notices::tests as fixtures;
        use crate::remote_runtime::{RemoteBootstrap, RemoteRuntime};
        use crate::runtime_wire::{
            CoreCommand, Frame, PROTOCOL_VERSION, WorkerState, read_frame, write_frame,
        };
        let id = "dispatch-renew";
        let (fixture, _shutdown) = idle_dispatch_fixture(id, "claude-code").await;
        let state = &fixture.state;
        let mut worker = fixtures::worker(id, "running");
        worker.background_tasks = Some(0);
        let (client, mut peer) = tokio::net::UnixStream::pair().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let broker = tokio::spawn(async move {
            assert!(matches!(
                read_frame(&mut peer).await.unwrap(),
                Some(Frame::Hello { .. })
            ));
            write_frame(
                &mut peer,
                &Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    controller_epoch: 1,
                    workers: vec![worker.clone()],
                },
            )
            .await
            .unwrap();
            loop {
                let Some(frame) = read_frame(&mut peer).await.unwrap() else {
                    panic!("Controller disconnected before requesting hibernation");
                };
                if let Frame::CoreCommand {
                    command:
                        CoreCommand::HibernateSession {
                            session_id,
                            command_id,
                            expected_worker_epoch,
                        },
                } = frame
                {
                    assert_eq!(session_id, id);
                    assert_eq!(expected_worker_epoch.as_deref(), Some("test-epoch"));
                    worker.state = WorkerState::Exited;
                    worker.exit_detail = Some("hibernated".into());
                    write_frame(
                        &mut peer,
                        &Frame::Snapshot {
                            worker: Box::new(worker),
                        },
                    )
                    .await
                    .unwrap();
                    // Dormancy requires the acknowledgement, not just the
                    // Exited snapshot. No further Hub event accompanies it.
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    write_frame(
                        &mut peer,
                        &Frame::CommandAck {
                            session_id,
                            command_id,
                            accepted: true,
                            reason: None,
                            busy: None,
                        },
                    )
                    .await
                    .unwrap();
                    break;
                }
            }
            let _ = stopped.await;
        });
        let bootstrap =
            RemoteBootstrap::from_stream(fixture._root.path().join("broker.sock"), client)
                .await
                .unwrap();
        let runtime = RemoteRuntime::new(
            state.hub.clone(),
            &bootstrap,
            "test-generation".into(),
            None,
        );
        state.runtime_router.install("hawk".into(), runtime.clone());
        runtime.start(bootstrap);
        tokio::time::timeout(Duration::from_secs(3), async {
            while !runtime.connected() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        state.hub.observe_worker_background_level(id, 0, None);
        let req = pop_owner_prompt(state, id);
        run_before_dispatch(state, &req).await;
        assert!(state.supervisor.is_dormant_for_renewal(id));
        assert!(
            state
                .hub
                .session_info(id)
                .unwrap()
                .meta
                .agent_session_id
                .is_none()
        );
        let context = crate::session_context::read(&state.hub, id).unwrap();
        let rollover = context.rollover.expect("renewal committed");
        assert_eq!(rollover.context_used, 100_000);
        assert_eq!(
            state.hub.observes_rollover_boundary(id, rollover.before),
            Some(true)
        );
        runtime.disconnect();
        stop.send(()).unwrap();
        broker.await.unwrap();
    }

    #[tokio::test]
    async fn dispatch_rollover_skips_a_keepalive_protected_worker() {
        use super::super::super::peer_notices::tests as fixtures;
        use crate::machine_protocol::{MachineCommand, MachineEvent};
        let id = "dispatch-protected";
        let (fixture, _shutdown) = idle_dispatch_fixture(id, "claude-deepseek").await;
        let state = &fixture.state;
        state
            .hub
            .set_owner_config_preference(
                id,
                "deepseek_cache_protection".into(),
                serde_json::json!(true),
                true,
            )
            .unwrap();
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(
            state.hub.clone(),
            vec![fixtures::worker(id, "running")],
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let connection =
            state
                .machine_control
                .install("hawk".into(), "keepalive".into(), false, 54, tx);
        state
            .machine_control
            .mark_hibernation_epoch_supported(&connection);
        runtime.attach_connection(connection.clone());
        runtime.set_hibernation_epoch_supported(true);
        state.runtime_router.install("hawk".into(), runtime.clone());
        let req = pop_owner_prompt(state, id);
        let reply = async {
            let command = tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
                .unwrap();
            let MachineCommand::AdapterRequest {
                request_id,
                adapter,
                ..
            } = command
            else {
                panic!("expected keepalive probe");
            };
            assert_eq!(adapter, "provider-cache-status");
            state.machine_control.record_remote(
                &connection,
                MachineEvent::AdapterResponse {
                    request_id,
                    accepted: true,
                    payload: Some(serde_json::json!({"state":"protected"})),
                    detail: None,
                    refusal: None,
                },
            );
        };
        tokio::join!(run_before_dispatch(state, &req), reply);
        assert!(!runtime.hibernation_pending(id));
        assert_eq!(
            state
                .hub
                .session_info(id)
                .unwrap()
                .meta
                .agent_session_id
                .as_deref(),
            Some("native-session")
        );
        assert!(
            crate::session_context::read(&state.hub, id)
                .unwrap()
                .rollover
                .is_none()
        );
    }

    #[tokio::test]
    async fn dispatch_rollover_refusal_or_timeout_keeps_the_prompt_and_native_context() {
        use super::super::super::peer_notices::tests as fixtures;
        for (id, already_pending) in [("dispatch-refused", true), ("dispatch-timeout", false)] {
            let (fixture, _shutdown) = idle_dispatch_fixture(id, "claude-code").await;
            let state = &fixture.state;
            let runtime = crate::remote_runtime::RemoteRuntime::for_test(
                state.hub.clone(),
                vec![fixtures::worker(id, "running")],
            );
            state.runtime_router.install("hawk".into(), runtime.clone());
            if already_pending {
                runtime.hibernate(id);
            }
            let req = pop_owner_prompt(state, id);
            tokio::time::timeout(
                super::DISPATCH_HIBERNATE_WAIT + Duration::from_secs(1),
                run_before_dispatch(state, &req),
            )
            .await
            .unwrap();
            assert!(runtime.hibernation_pending(id));
            assert_eq!(
                state
                    .hub
                    .session_info(id)
                    .unwrap()
                    .meta
                    .agent_session_id
                    .as_deref(),
                Some("native-session")
            );
            assert!(
                crate::session_context::read(&state.hub, id)
                    .unwrap()
                    .rollover
                    .is_none()
            );
        }
    }

    #[tokio::test]
    async fn sol_delegation_delivery_only_committed_renewal_resets_state() {
        use super::super::super::peer_notices::tests as fixtures;
        use crate::core::Status;
        use cowboy::sol_delegation_delivery::{self, Claim, DeliveryState};

        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let id = "parent";
        fixture.add(id, "claude-code", false).await;
        state.hub.set_agent_session_id(id, "native".into());
        let key = sol_delegation_delivery::key(id);
        let delivered = DeliveryState {
            delivered: Some(true),
            epoch: 4,
            claimed: Some(Claim {
                cmid: "legacy-off".into(),
                target: false,
                text: "legacy off".into(),
            }),
        };
        let marker = sol_delegation_delivery::setting_key(id);
        crate::server::sol_delegation::seed_legacy_setting(state, id, true).await;
        state
            .hub
            .load_settings(vec![(key.clone(), serde_json::json!(delivered))]);
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![]);
        state.runtime_router.install("hawk".into(), runtime);
        state.hub.set_status(id, Status::Running, None);
        let meta = state.hub.session_info(id).unwrap().meta;
        let before = state.hub.next_event_seq(id).unwrap();
        assert!(matches!(
            super::commit_rollover(state, &meta, Default::default(), "native", before, 60_000)
                .await,
            Err("raced")
        ));
        assert_eq!(state.hub.setting(&key), Some(serde_json::json!(delivered)));
        assert_eq!(state.hub.setting(&marker).unwrap()["enabled"], true);
        assert!(crate::server::sol_delegation::has_legacy_context(
            &state.hub, id
        ));

        state.hub.set_status(id, Status::Exited, None);
        let meta = state.hub.session_info(id).unwrap().meta;
        let before = state.hub.next_event_seq(id).unwrap();
        super::commit_rollover(
            state,
            &meta,
            crate::session_context::read(&state.hub, id).unwrap_or_default(),
            "native",
            before,
            60_000,
        )
        .await
        .unwrap();
        let reset: DeliveryState =
            serde_json::from_value(state.hub.setting(&key).unwrap()).unwrap();
        assert_eq!(
            reset,
            DeliveryState {
                epoch: 5,
                ..DeliveryState::default()
            }
        );
        assert_eq!(state.hub.setting(&marker).unwrap()["enabled"], false);
        assert!(!crate::server::sol_delegation::has_legacy_context(
            &state.hub, id
        ));
    }

    #[tokio::test]
    async fn rollover_hibernates_idle_delegates_at_thirty_minutes_only_without_a_watch() {
        use super::super::super::peer_notices::tests as fixtures;
        use super::{DELEGATED_IDLE_HIBERNATE, evaluate_hibernate_candidate, override_key};
        use crate::agent_model::{SessionUsage, Status};

        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        fixture.add("planner", "codex", false).await;
        let store = state.store.as_ref().unwrap();
        for provider in ["codex", "claude-code"] {
            let id = format!("{provider}-executor");
            fixture.add(&id, provider, false).await;
            let restore = |mut loaded: crate::store::LoadedSession, idle: Duration| {
                loaded.meta.status = Status::Running;
                loaded.meta.agent_session_id = Some("native-session".into());
                loaded.meta.context_used = 10_000;
                loaded.meta.usage = Some(SessionUsage {
                    used: 10_000,
                    size: 100_000,
                    raw: serde_json::Value::Null,
                    observed_at_ms: 1,
                    compacted_at_ms: Some(2),
                });
                loaded.last_event_at_ms =
                    Some(chrono::Utc::now().timestamp_millis() - idle.as_millis() as i64);
                fixtures::restore_loaded(&state.hub, loaded);
                state.hub.set_status(&id, Status::Running, None);
                // A live worker that reported no background work.
                state.hub.observe_worker_background_level(&id, 0, None);
            };
            let load = || async {
                store
                    .load_all()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|row| row.meta.id == id)
                    .unwrap()
            };
            restore(
                load().await,
                DELEGATED_IDLE_HIBERNATE - Duration::from_mins(1),
            );
            let runtime = crate::remote_runtime::RemoteRuntime::for_test(
                state.hub.clone(),
                vec![fixtures::worker(&id, "running")],
            );
            state.runtime_router.install("hawk".into(), runtime.clone());
            let evaluate =
                || evaluate_hibernate_candidate(state, state.hub.session_info(&id).unwrap().meta);
            state.hub.set_setting(
                format!("{}{id}", crate::core::settings_keys::DELEGATION_TASK_PREFIX),
                serde_json::json!({"task_id":"delegate"}),
            );
            // Delegate retention is independent of the rollover setting.
            state
                .hub
                .set_setting(override_key(&id), serde_json::json!(false));
            evaluate().await;
            assert!(
                !runtime.hibernation_pending(&id),
                "{provider}: before 30 minutes"
            );
            restore(
                load().await,
                DELEGATED_IDLE_HIBERNATE + Duration::from_mins(1),
            );
            let watch = fixtures::open_watch(state, &id);
            evaluate().await;
            assert!(!runtime.hibernation_pending(&id), "{provider}: watched");
            drop(watch);
            evaluate().await;
            assert!(
                runtime.hibernation_pending(&id),
                "{provider}: idle, unwatched and small"
            );
        }
    }

    #[tokio::test]
    async fn only_a_kept_antigravity_worker_sleeps_after_a_failed_turn() {
        use super::super::super::peer_notices::tests as fixtures;
        use super::{DELEGATED_IDLE_HIBERNATE, evaluate_hibernate_candidate};
        use crate::agent_model::Status;

        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let limit = DELEGATED_IDLE_HIBERNATE;
        let minute = Duration::from_mins(1);
        for (id, provider, status, kept, idle, sleeps) in [
            (
                "agy-kept",
                "antigravity",
                Status::Crashed,
                true,
                limit + minute,
                true,
            ),
            (
                "agy-recent",
                "antigravity",
                Status::Crashed,
                true,
                limit - minute,
                false,
            ),
            (
                "agy-lost",
                "antigravity",
                Status::Crashed,
                false,
                limit + minute,
                false,
            ),
            (
                "agy-running",
                "antigravity",
                Status::Running,
                false,
                limit + minute,
                true,
            ),
            (
                "claude-kept",
                "claude-code",
                Status::Crashed,
                true,
                limit + minute,
                false,
            ),
            (
                "codex-kept",
                "codex",
                Status::Crashed,
                true,
                limit + minute,
                false,
            ),
        ] {
            fixture.add(id, provider, false).await;
            let mut loaded = store
                .load_all()
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.meta.id == id)
                .unwrap();
            loaded.meta.status = Status::Running;
            loaded.meta.agent_session_id = Some("native-session".into());
            loaded.last_event_at_ms =
                Some(chrono::Utc::now().timestamp_millis() - idle.as_millis() as i64);
            fixtures::restore_loaded(&state.hub, loaded);
            state
                .hub
                .set_status(id, status, Some("rate_limited".into()));
            state.hub.observe_worker_background_level(id, 0, None);
            state.hub.set_setting(
                format!("{}{id}", crate::core::settings_keys::DELEGATION_TASK_PREFIX),
                serde_json::json!({"task_id":"delegate"}),
            );
            let runtime = crate::remote_runtime::RemoteRuntime::for_test(
                state.hub.clone(),
                vec![fixtures::worker(id, "running")],
            );
            state.runtime_router.install("hawk".into(), runtime.clone());
            // A new connection reports its workers first, which clears the mark.
            state.hub.set_recoverable_live_worker(id, kept);
            let meta = state.hub.session_info(id).unwrap().meta;
            assert_eq!((meta.status, meta.recoverable_live_worker), (status, kept));
            evaluate_hibernate_candidate(state, meta).await;
            assert_eq!(runtime.hibernation_pending(id), sleeps, "{id}");
        }
    }

    #[tokio::test]
    async fn delegated_executor_retention_respects_provider_cache_and_context_quality() {
        use super::super::super::peer_notices::tests as fixtures;
        let fixture = fixtures::fixture().await;
        fixture.add("planner", "codex", false).await;
        let state = &fixture.state;

        for (id, provider, used, stale, minutes) in [
            ("warm-codex", "codex", 80_000, false, 240),
            ("warm-claude", "claude-code", 100_000, false, 60),
            ("warm-antigravity", "antigravity", 100_000, false, 60),
            ("small-codex", "codex", 79_999, false, 30),
            ("stale-claude", "claude-code", 100_000, true, 30),
            ("no-cache-preset", "grok", 100_000, false, 30),
        ] {
            let mut meta = fixture.add(id, provider, false).await;
            meta.context_used = used;
            meta.usage = Some(SessionUsage {
                used,
                size: 200_000,
                raw: serde_json::Value::Null,
                observed_at_ms: 1,
                compacted_at_ms: stale.then_some(2),
            });
            state.hub.set_setting(
                format!("{}{id}", crate::core::settings_keys::DELEGATION_TASK_PREFIX),
                serde_json::json!({"task_id":"delegate"}),
            );
            // Retention follows the cache window even with renewal disabled.
            state
                .hub
                .set_setting(super::override_key(id), serde_json::json!(false));
            assert_eq!(
                super::hibernation_thresholds(state, &meta).await,
                Some((Duration::from_mins(minutes), None)),
                "{id}: unwatched"
            );
            let watch = fixtures::open_watch(state, id);
            assert_eq!(
                super::hibernation_thresholds(state, &meta).await,
                None,
                "{id}: watched"
            );
            drop(watch);
        }
    }

    async fn rollover_view_json(state: &AppState, id: &str) -> serde_json::Value {
        let response = super::view(state, id).await;
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 16_384)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn rollover_view_defaults_codex_to_240m_and_respects_null_opt_out() {
        let id = "view-codex";
        let fixture = dormant_fixture(id, "codex", 241).await;
        let state = &fixture.state;
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["policy"]["idle_minutes"], 240);
        assert_eq!(view["policy"]["enabled"], true);
        assert_eq!(view["due"], true);
        assert_eq!(view["renewal_blocked_by"], serde_json::Value::Null);

        state
            .store
            .as_ref()
            .unwrap()
            .approved_preferences_for_test(
                crate::server::capability_exposure::test_support::OWNER_ID,
                "test-rollover",
                &crate::store::preferences::PreferenceChange {
                    scope: crate::context_rollover::PREFERENCE_SCOPE.into(),
                    expected_revision: 0,
                    changes: serde_json::json!({"idle_minutes":{"codex":null}}),
                },
            )
            .await
            .unwrap();
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["policy"]["idle_minutes"], serde_json::Value::Null);
        assert_eq!(view["due"], false);
        assert_eq!(view["renewal_blocked_by"], "no_preset");
        assert_eq!(
            view["cold_resume_estimate"],
            serde_json::json!({
                "threshold_minutes":240,
                "context_tokens":100_000,
                "context_stale":false,
                "likely_cold":true,
            })
        );
    }

    #[tokio::test]
    async fn rollover_view_estimates_cold_resume_with_renewal_disabled() {
        let id = "view-claude-disabled";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        fixture
            .state
            .hub
            .set_setting(super::override_key(id), serde_json::json!(false));
        let view = rollover_view_json(&fixture.state, id).await;
        assert_eq!(view["policy"]["enabled"], false);
        assert_eq!(view["due"], false);
        assert_eq!(view["renewal_blocked_by"], "disabled");
        assert_eq!(view["cold_resume_estimate"]["threshold_minutes"], 60);
        assert_eq!(view["cold_resume_estimate"]["likely_cold"], true);
    }

    #[tokio::test]
    async fn rollover_view_estimates_cold_resume_for_native_fork() {
        let id = "view-native-fork";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        fixture.state.hub.stage_fork(
            id,
            &serde_json::from_value(serde_json::json!({
                "source_session_id":"source",
                "source_agent_session_id":"source-native",
                "operation":"fork-op",
                "state":"forked",
            }))
            .unwrap(),
        );
        let view = rollover_view_json(&fixture.state, id).await;
        assert_eq!(view["policy_restricted"], true);
        assert_eq!(view["due"], false);
        assert_eq!(view["renewal_blocked_by"], "fork");
        assert_eq!(view["cold_resume_estimate"]["likely_cold"], true);
    }

    #[tokio::test]
    async fn rollover_view_estimates_cold_resume_with_background_work() {
        let id = "view-background-work";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        fixture
            .state
            .hub
            .project_unified_background_tasks(id, 1, 0, 0, false);
        let view = rollover_view_json(&fixture.state, id).await;
        assert_eq!(view["pending_work"], true);
        assert_eq!(view["due"], false);
        assert_eq!(view["renewal_blocked_by"], "background");
        assert_eq!(view["cold_resume_estimate"]["likely_cold"], true);
    }

    #[tokio::test]
    async fn not_eligible_names_unknown_and_known_worker_pins_apart() {
        use super::super::super::peer_notices::tests as fixtures;
        let id = "ineligible-worker-pins";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        let state = &fixture.state;
        let reason = || ineligible_reason(state, &state.hub.session_info(id).unwrap().meta);
        assert_eq!(reason(), None);

        state.hub.set_status(id, Status::Running, None);
        let mut worker = fixtures::worker(id, "running");
        worker.background_tasks = Some(0);
        worker.reports_worker_pins = true;
        // A source that cannot prove its work ended leaves the total unknown.
        worker.worker_pinned_background_tasks = None;
        state.hub.observe_worker_background_snapshot(&worker);
        assert_eq!(reason(), Some("worker_pins_unknown"));
        worker.worker_pinned_background_tasks = Some(1);
        state.hub.observe_worker_background_snapshot(&worker);
        assert_eq!(reason(), Some("worker_pinned"));
        worker.worker_pinned_background_tasks = Some(0);
        state.hub.observe_worker_background_snapshot(&worker);
        assert_eq!(reason(), None);
        assert!(ordinary(state, &state.hub.session_info(id).unwrap().meta));
    }

    #[tokio::test]
    async fn rollover_view_distinguishes_hibernatable_workers_from_unsettled_hibernation() {
        use super::super::super::peer_notices::tests as fixtures;
        let id = "view-live-worker";
        let fixture = dormant_fixture(id, "claude-code", 61).await;
        let state = &fixture.state;
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["due"], true);
        assert_eq!(view["renewal_blocked_by"], serde_json::Value::Null);

        let runtime = crate::remote_runtime::RemoteRuntime::for_test(
            state.hub.clone(),
            vec![fixtures::worker(id, "running")],
        );
        state.runtime_router.install("hawk".into(), runtime.clone());
        state.hub.set_status(id, Status::Running, None);
        state.hub.observe_worker_background_level(id, 0, None);
        // Ordinary idle workers don't need the special keepalive handoff
        // capability to hibernate on their next dispatch.
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["dormant"], false);
        assert_eq!(view["keepalive_handoff_supported"], false);
        assert_eq!(view["renewal_blocked_by"], serde_json::Value::Null);

        runtime.hibernate(id);
        assert!(runtime.hibernation_pending(id));
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["renewal_blocked_by"], "live_worker");
        state.hub.set_status(id, Status::Exited, None);
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["dormant"], false);
        assert_eq!(view["renewal_blocked_by"], "live_worker");
    }

    #[tokio::test]
    async fn rollover_view_reports_missing_keepalive_handoff_support() {
        use super::super::super::peer_notices::tests as fixtures;
        let id = "view-keepalive-worker";
        let (fixture, _shutdown) = idle_dispatch_fixture(id, "claude-deepseek").await;
        let state = &fixture.state;
        state
            .hub
            .set_owner_config_preference(
                id,
                "deepseek_cache_protection".into(),
                serde_json::json!(true),
                true,
            )
            .unwrap();
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(
            state.hub.clone(),
            vec![fixtures::worker(id, "running")],
        );
        state.runtime_router.install("hawk".into(), runtime);
        let view = rollover_view_json(state, id).await;
        assert_eq!(view["keepalive_handoff_supported"], false);
        assert_eq!(view["renewal_blocked_by"], "live_worker");
    }

    #[test]
    fn a_verified_zero_is_small_in_shadow_and_missing_stays_unknown() {
        assert_eq!(shadow_gate(None, Some(80_000)), "usage_unknown");
        assert_eq!(shadow_gate(Some(0), Some(80_000)), "small_context");
        assert_eq!(shadow_gate(Some(80_000), Some(80_000)), "passes");
    }

    #[test]
    fn rollover_allows_owner_prompts_verified_owner_drafts_and_completion_notices_only() {
        let verified_schedule = DeliveryOrigin::cowboy("schedule_owner");
        let schedule = DeliveryOrigin::cowboy("schedule");
        let unverified_schedule = DeliveryOrigin::cowboy("schedule_unverified");
        // Direct owner prompt: allowed.
        assert!(allows_rollover(
            Some(&DeliveryOrigin::Owner),
            &DeliveryOrigin::Owner,
            &DeliveryOrigin::Owner,
            "user-1"
        ));
        // Verified owner-authored & owner-scheduled draft: allowed.
        assert!(allows_rollover(
            Some(&DeliveryOrigin::Owner),
            &verified_schedule,
            &verified_schedule,
            "sched-sess-1-draft-1"
        ));
        // Legacy persisted `"schedule"` marker fails closed after upgrade.
        assert!(!allows_rollover(
            Some(&DeliveryOrigin::Owner),
            &schedule,
            &schedule,
            "sched-sess-1-draft-legacy"
        ));
        assert!(!allows_rollover(
            Some(&DeliveryOrigin::Owner),
            &unverified_schedule,
            &unverified_schedule,
            "sched-sess-1-draft-unverified"
        ));
        // Agent ScheduleWakeup (`__wake__` and non-owner origin): denied.
        assert!(!allows_rollover(
            Some(&schedule),
            &schedule,
            &schedule,
            "__wake__sess-1-123"
        ));
        assert!(!allows_rollover(
            Some(&DeliveryOrigin::Owner),
            &schedule,
            &schedule,
            "__wake__sess-1-123"
        ));
        // Legacy scheduled draft with unknown authorship (`origin == None`): denied.
        assert!(!allows_rollover(
            None,
            &schedule,
            &schedule,
            "sched-sess-1-legacy"
        ));
        // Completion notices from their Cowboy producer: allowed, so a
        // dormant parent woken by a finished child renews instead of
        // resuming its whole context into an expired cache.
        for (cmid, source) in [
            ("session-notice:child-1:agent-abc", "session_notice"),
            ("call-notice:call-123", "managed_call"),
            ("bg-command-notice:cmd-1", "background_command"),
            ("subagent-notice:sub-1:3", "subagent"),
            ("workflow-notice:wf-1", "workflow"),
        ] {
            let producer = DeliveryOrigin::cowboy(source);
            assert!(
                allows_rollover(Some(&producer), &producer, &producer, cmid),
                "{cmid}"
            );
            // Another origin reusing the namespace is not a notice.
            for other in [
                DeliveryOrigin::Owner,
                DeliveryOrigin::Automation,
                DeliveryOrigin::peer("peer-sess"),
            ] {
                assert!(
                    !allows_rollover(Some(&other), &other, &other, cmid),
                    "{cmid} from {other:?}"
                );
            }
        }
        // Advisory peer reminders and swarm wakeups: denied.
        let notice = DeliveryOrigin::cowboy("session_notice");
        assert!(!allows_rollover(
            Some(&notice),
            &notice,
            &notice,
            "session-notice:child-1:r1"
        ));
        let swarm = DeliveryOrigin::cowboy("swarm");
        assert!(!allows_rollover(
            Some(&swarm),
            &swarm,
            &swarm,
            "swarm-notice:sw-1:p-1:2"
        ));
        // Non-owner origins (direct or scheduled): denied.
        for origin in [
            DeliveryOrigin::Automation,
            DeliveryOrigin::peer("peer-sess"),
            DeliveryOrigin::cowboy("managed_call"),
            DeliveryOrigin::cowboy("superagent"),
            DeliveryOrigin::cowboy("legacy_queue"),
        ] {
            assert!(
                !allows_rollover(Some(&origin), &origin, &origin, "msg-1"),
                "unexpected direct allow: {origin:?}"
            );
            assert!(
                !allows_rollover(Some(&origin), &schedule, &origin, "sched-1"),
                "unexpected scheduled allow: {origin:?}"
            );
        }
    }

    #[test]
    fn shadow_candidate_stage_evaluates_codex_and_deepseek_and_respects_opt_outs_and_antigravity() {
        let base_policy = Policy {
            enabled: false,
            session_override: None,
            idle_minutes: None,
            min_context_tokens: 80_000,
        };
        // DeepSeek: warm at 300m, due at 360m.
        assert_eq!(
            shadow_candidate_stage(
                "claude-deepseek",
                Some(&base_policy),
                None,
                Duration::from_mins(300)
            ),
            Err(("cache_warm", Some(360 * 60_000)))
        );
        assert!(
            shadow_candidate_stage(
                "claude-deepseek",
                Some(&base_policy),
                None,
                Duration::from_mins(360)
            )
            .is_ok()
        );

        // Explicit opt-outs (global, per-provider null, or session override false) disable shadow.
        let global_off = serde_json::json!({"enabled": false});
        assert_eq!(
            shadow_candidate_stage(
                "claude-deepseek",
                Some(&base_policy),
                Some(&global_off),
                Duration::from_mins(420)
            ),
            Err(("disabled", Some(360 * 60_000)))
        );
        let provider_null = serde_json::json!({"idle_minutes": {"claude-deepseek": null}});
        assert_eq!(
            shadow_candidate_stage(
                "claude-deepseek",
                Some(&base_policy),
                Some(&provider_null),
                Duration::from_mins(420)
            ),
            Err(("disabled", Some(360 * 60_000)))
        );
        let session_off = Policy {
            session_override: Some(false),
            ..base_policy.clone()
        };
        assert_eq!(
            shadow_candidate_stage(
                "claude-deepseek",
                Some(&session_off),
                None,
                Duration::from_mins(420)
            ),
            Err(("disabled", Some(360 * 60_000)))
        );

        // Providers with active built-in defaults (claude-code, antigravity, codex)
        // or no candidate preset (grok) stay no_preset in shadow.
        for provider in ["claude-code", "antigravity", "codex", "grok"] {
            assert_eq!(
                shadow_candidate_stage(
                    provider,
                    Some(&base_policy),
                    None,
                    Duration::from_mins(600)
                ),
                Err(("no_preset", None)),
                "{provider}"
            );
        }
    }

    #[test]
    fn keepalive_status_is_inactive_fails_closed_for_protected_or_unknown_payloads() {
        assert!(keepalive_status_is_inactive(&serde_json::json!({
            "state": "inactive",
            "algorithm": "adaptive-replay-v1"
        })));
        assert!(!keepalive_status_is_inactive(&serde_json::json!({
            "state": "protected",
            "attempts": 2
        })));
        assert!(!keepalive_status_is_inactive(&serde_json::json!({
            "state": "disabled"
        })));
        assert!(!keepalive_status_is_inactive(&serde_json::json!({})));
    }
}
