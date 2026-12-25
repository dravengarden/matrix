//! Per-instance supervision: deadlines, grace, leases, periodic verification
//! and launcher events.

use super::*;

#[derive(Default)]
pub(super) struct GrowthRetry {
    delay: Duration,
    retry_at: Option<Instant>,
    warn_at: Option<Instant>,
}

impl GrowthRetry {
    fn ready(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    /// Back off independently for each unit, warning at most once a minute.
    fn failed(&mut self, now: Instant) -> bool {
        self.delay = (self.delay * 2).clamp(Duration::from_secs(5), Duration::from_secs(60));
        self.retry_at = Some(now + self.delay);
        if self.warn_at.is_some_and(|at| now < at) {
            return false;
        }
        self.warn_at = Some(now + Duration::from_secs(60));
        true
    }

    fn succeeded(&mut self) {
        *self = Self::default();
    }
}

impl BrowserManager {
    pub(super) fn spawn_supervisor(self: &Arc<Self>, instance: &Arc<Instance>) {
        let manager = Arc::downgrade(self);
        let instance = Arc::clone(instance);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SUPERVISOR_TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(manager) = manager.upgrade() else {
                    return;
                };
                if manager.supervise(&instance).await {
                    return;
                }
            }
        });
    }

    /// One supervision tick; `true` once the instance is gone.
    pub(super) async fn supervise(self: &Arc<Self>, instance: &Arc<Instance>) -> bool {
        let now = Instant::now();
        let (phase, expired_attachment, grace_expired, snapshot_due) = {
            let live = instance.live.lock();
            (
                live.phase,
                live.attachment
                    .as_ref()
                    .filter(|attachment| attachment.lease_expires <= now)
                    .map(|attachment| attachment.id.clone()),
                live.detached_since
                    .filter(|since| *since + instance.settings.hibernate_after <= now),
                live.phase == Phase::Attached
                    && live.last_periodic + instance.settings.snapshot_interval <= now,
            )
        };
        if phase == Phase::Stopping {
            return true;
        }
        // A latch another path set (a stop that was then abandoned, or a
        // waiter that counted the last denial), an expired deadline, or loss
        // of Machine floor authorization is enforced immediately on this tick.
        if let Some(reason) = instance
            .latched_reason()
            .or_else(|| (now >= instance.deadline()).then_some(Reason::Deadline))
            .or_else(|| require_live_floor(instance).err())
        {
            let event = self
                .stop_instance(instance, reason, StopMode::Forced, None)
                .await;
            self.send_state(event);
            return true;
        }
        if let Some(attachment_id) = expired_attachment
            && expire_attachment(instance, &attachment_id, now)
        {
            tracing::info!(event_name = signal_codes::SignalCode::BrowserViewerDetached.as_str(),
                browser_instance = %instance.instance_id, browser_attachment = %attachment_id,
                browser_cause = "lease_expired", "browser viewer lease expired");
            self.send_state(instance.state(None));
        }
        if let Some(since) = grace_expired
            && instance.live.lock().phase == Phase::Detached
        {
            // Supervision never blocks on a snapshot copy or on the
            // account lifecycle lock (a publication, a reset, another
            // stop): while a copy runs or the lock is held, the grace stop
            // is put off to a later tick (the cap above still ends it). A
            // viewer attaching meanwhile renews the instance, so the
            // detached interval that expired is re-checked atomically with
            // the transition to `Stopping`. The deadline is not idleness
            // and stops unconditionally.
            let stopped = self
                .stop_between_copies(
                    instance,
                    Reason::Grace,
                    LifecycleWait::Never,
                    || Ok(()),
                    |live| {
                        if still_idle(live, instance.settings.hibernate_after, since) {
                            Ok(())
                        } else {
                            Err(IdleRenewed)
                        }
                    },
                )
                .await;
            match stopped {
                Ok(Some(event)) => {
                    self.send_state(event);
                    return true;
                }
                Ok(None) => {}
                Err(IdleRenewed) => {
                    tracing::info!(event_name = signal_codes::SignalCode::BrowserGraceRenewed.as_str(), browser_instance = %instance.instance_id, "browser grace stop abandoned: the instance was attached meanwhile");
                }
            }
        }
        if claim_scan(instance, now)
            && let Err(reason) = self.recheck_periodic_async(instance).await
        {
            let event = self
                .stop_instance(instance, reason, StopMode::Forced, None)
                .await;
            self.send_state(event);
            return true;
        }
        // Shortly before the cap the instance stops gracefully: the browser
        // flushes and its profile is snapshotted, where the cap itself only
        // kills and loses everything since the last published generation.
        // It comes after this tick's lease expiry and due scan and, like
        // the grace stop, is put off while a copy runs; the stop-time copy
        // itself ends at the cap (`stop_with_snapshot`).
        if now >= instance.graceful_deadline() {
            let stopped = self
                .stop_between_copies(
                    instance,
                    Reason::Deadline,
                    LifecycleWait::Never,
                    || Ok::<(), std::convert::Infallible>(()),
                    |_| Ok(()),
                )
                .await;
            if let Ok(Some(event)) = stopped {
                self.send_state(event);
                return true;
            }
        }
        if let Ok(mut control) = instance.control.try_lock() {
            match control.next_event(Duration::from_millis(20)).await {
                Ok(Some(LauncherEvent::Exited { process, code })) => {
                    drop(control);
                    tracing::warn!(event_name = signal_codes::SignalCode::BrowserProcessExited.as_str(), browser_instance = %instance.instance_id, %process, exit_code = ?code, "browser process exited");
                    let event = self
                        .stop_instance(instance, Reason::Failed, StopMode::Forced, None)
                        .await;
                    self.send_state(event);
                    return true;
                }
                Ok(Some(LauncherEvent::Error { kind, message })) => {
                    tracing::warn!(event_name = signal_codes::SignalCode::BrowserLauncherError.as_str(), browser_instance = %instance.instance_id, browser_cause = ?kind, %message, "launcher reported an error");
                }
                Ok(_) => {}
                Err(error) => {
                    drop(control);
                    tracing::warn!(event_name = signal_codes::SignalCode::BrowserControlFailed.as_str(), %error, browser_instance = %instance.instance_id, "launcher control socket failed");
                    let event = self
                        .stop_instance(instance, Reason::Failed, StopMode::Forced, None)
                        .await;
                    self.send_state(event);
                    return true;
                }
            }
        }
        self.grow_if_needed(instance);
        // None once the graceful stop ahead of the cap is due, which makes
        // its own copy (the admission of a periodic copy refuses it too, on
        // the time it has under the lifecycle lock).
        if snapshot_due && !instance.copy_running() && now < instance.graceful_deadline() {
            // The copy runs as its own job; a failure waits a full interval.
            instance.live.lock().last_periodic = now;
            self.spawn_snapshot(instance);
        }
        false
    }

    /// Never stall lease expiry or periodic checks on systemd. Only one
    /// task can own a step, from admission through the read-back.
    pub(super) fn grow_if_needed(&self, instance: &Arc<Instance>) {
        // Adopted instances start supervision while later survivors may
        // still be absent from the ledger, including during retry passes.
        if self.inventory_unresolved() {
            return;
        }
        let slot = self.slot(&instance.account_id);
        let Ok(lifecycle) = Arc::clone(&slot.lifecycle).try_lock_owned() else {
            return;
        };
        {
            let live = instance.live.lock();
            if live.phase == Phase::Stopping || !live.growth_retry.ready(Instant::now()) {
                return;
            }
        }
        if instance.copy_running() {
            return;
        }
        let Some(budget) = instance
            .capacity
            .lock()
            .as_ref()
            .and_then(CapacityGuard::memory_bytes)
        else {
            return;
        };
        let Some(step) = growth_step(
            self.ledger,
            &instance.settings,
            budget,
            &instance.cgroup_dir,
            self.headroom,
        ) else {
            return;
        };
        let instance = Arc::clone(instance);
        tokio::spawn(async move {
            let _lifecycle = lifecycle;
            let limits = admitted_limits(&instance.settings, budget + step.bytes());
            if let Err(error) = unit::raise(
                &instance.unit,
                &instance.invocation_id,
                &instance.cgroup_dir,
                limits,
            )
            .await
            {
                if instance.live.lock().growth_retry.failed(Instant::now()) {
                    tracing::warn!(%error, browser_instance = %instance.instance_id, "browser budget growth failed");
                }
                if unit::verify_budget(Some(&instance.cgroup_dir), budget).is_ok() {
                    return;
                }
                // A failed revert must never leave an uncharged raised limit.
                // The stop refunds both grants on confirmed exit.
                latch_forced(&instance, Reason::Failed);
            } else {
                instance.live.lock().growth_retry.succeeded();
                tracing::info!(browser_instance = %instance.instance_id, budget_bytes = limits.memory_max, "browser budget grew");
            }
            if let Some(slot) = instance.capacity.lock().as_mut() {
                slot.grow(step);
            }
        });
    }

    /// Cheap confinement evidence: pins, socket scan and runtime directory.
    /// A scan the ptrace access check denied is [`Recheck::Unverified`]:
    /// operations refuse it, and only periodic supervision may wait for it.
    pub(super) fn recheck(&self, instance: &Arc<Instance>) -> Result<(), Recheck> {
        {
            let live = instance.live.lock();
            if !live.verified.pins_hold() {
                // Pinned processes exit during a deliberate stop (which
                // enters `Stopping` before it stops anything): that is not a
                // finding, and latching it would discard the stop's final
                // snapshot. Otherwise a lost pin is latched like any other.
                let stopping = live.phase == Phase::Stopping;
                drop(live);
                if !stopping {
                    latch_forced(instance, Reason::ConfinementUnverified);
                }
                return Err(Recheck::Stop(Reason::ConfinementUnverified));
            }
        }
        let checked = self.recheck_unlatched(instance);
        if let Err(Recheck::Stop(reason)) = checked
            && !torn_down_by_stop(instance)
        {
            // A definite finding is latched like the denial limit, so no
            // renewed use can abandon the stop it requires and nothing is
            // published meanwhile, whichever caller found it.
            latch_forced(instance, reason);
        }
        checked
    }

    /// The socket scan and runtime directory checks.
    fn recheck_unlatched(&self, instance: &Arc<Instance>) -> Result<(), Recheck> {
        if !browser_floor_permits(instance.policy_variant, instance.network) {
            return Err(Recheck::Stop(Reason::ConfinementUnverified));
        }
        let denied = match verify::scan_sockets_periodic(&instance.cgroup_dir) {
            Ok(()) => false,
            Err(verify::ScanFailure::Violation(violation)) => {
                tracing::warn!(event_name = signal_codes::SignalCode::BrowserScanViolation.as_str(),
                    browser_instance = %instance.instance_id, detail = %violation,
                    "browser socket scan violation");
                return Err(Recheck::Stop(Reason::ListenerDetected));
            }
            Err(verify::ScanFailure::Denied(violation)) => {
                tracing::info!(event_name = signal_codes::SignalCode::BrowserScanDenied.as_str(),
                    browser_instance = %instance.instance_id, detail = %violation,
                    "browser socket scan denied");
                true
            }
        };
        // Checked even after a denial: an observable violation stops now.
        if let Err(violation) = verify::runtime_directory_clean(&instance.runtime_dir) {
            tracing::warn!(event_name = signal_codes::SignalCode::BrowserRuntimeDirViolation.as_str(),
                browser_instance = %instance.instance_id, detail = %violation,
                "browser runtime directory violation");
            return Err(Recheck::Stop(Reason::ConfinementUnverified));
        }
        if denied {
            return Err(Recheck::Unverified);
        }
        Ok(())
    }

    /// Offload the periodic cgroup/socket/runtime-dir walk onto Tokio's
    /// blocking pool and revalidate the instance before applying the result.
    pub(super) async fn recheck_periodic_async(
        &self,
        instance: &Arc<Instance>,
    ) -> Result<(), Reason> {
        {
            let live = instance.live.lock();
            if live.phase == Phase::Stopping {
                return Ok(());
            }
            if !live.verified.pins_hold() {
                instance.record_latch(Reason::ConfinementUnverified);
                drop(live);
                instance.cancel_copy();
                return Err(Reason::ConfinementUnverified);
            }
        }
        require_live_floor(instance)?;
        let cgroup_dir = instance.cgroup_dir.clone();
        let runtime_dir = instance.runtime_dir.clone();
        let instance_id = instance.instance_id.clone();
        let floor_label_check = self.floor_confinement_snapshot(instance);
        let scan = tokio::task::spawn_blocking(move || {
            if let Some(check) = floor_label_check {
                verify_floor_confinement(&instance_id, &cgroup_dir, &check)?;
            }
            let denied = match verify::scan_sockets_periodic(&cgroup_dir) {
                Ok(()) => false,
                Err(verify::ScanFailure::Violation(violation)) => {
                    tracing::warn!(
                        event_name = signal_codes::SignalCode::BrowserScanViolation.as_str(),
                        browser_instance = %instance_id,
                        detail = %violation,
                        "browser socket scan violation"
                    );
                    return Err(Recheck::Stop(Reason::ListenerDetected));
                }
                Err(verify::ScanFailure::Denied(violation)) => {
                    tracing::info!(
                        event_name = signal_codes::SignalCode::BrowserScanDenied.as_str(),
                        browser_instance = %instance_id,
                        detail = %violation,
                        "browser socket scan denied"
                    );
                    true
                }
            };
            if let Err(violation) = verify::runtime_directory_clean(&runtime_dir) {
                tracing::warn!(
                    event_name = signal_codes::SignalCode::BrowserRuntimeDirViolation.as_str(),
                    browser_instance = %instance_id,
                    detail = %violation,
                    "browser runtime directory violation"
                );
                return Err(Recheck::Stop(Reason::ConfinementUnverified));
            }
            if denied {
                return Err(Recheck::Unverified);
            }
            Ok(())
        })
        .await
        .unwrap_or(Err(Recheck::Unverified));

        require_live_floor(instance)?;
        // Apply phase validation, pin checks, and denial-counter updates under
        // one live-state lock: ignore clean or inconclusive scans superseded by
        // teardown while preserving definite violations in a populated cgroup.
        let outcome = {
            let mut live = instance.live.lock();
            let stopping = live.phase == Phase::Stopping;
            let pins_ok = live.verified.pins_hold();
            match scan {
                Ok(()) => {
                    if stopping {
                        Ok(())
                    } else if !pins_ok {
                        instance.record_latch(Reason::ConfinementUnverified);
                        Err((Reason::ConfinementUnverified, false))
                    } else {
                        live.scan_denied = 0;
                        Ok(())
                    }
                }
                Err(Recheck::Unverified) => {
                    if stopping {
                        Ok(())
                    } else if !pins_ok {
                        instance.record_latch(Reason::ConfinementUnverified);
                        Err((Reason::ConfinementUnverified, false))
                    } else {
                        live.scan_denied = live.scan_denied.saturating_add(1);
                        if let Some(soon) = Instant::now()
                            .checked_sub(SOCKET_SCAN_INTERVAL.saturating_sub(SCAN_DENIED_RETRY))
                        {
                            live.last_scan = soon;
                        }
                        if live.scan_denied >= SCAN_DENIED_LIMIT {
                            tracing::warn!(
                                event_name = signal_codes::SignalCode::BrowserScanUnverified.as_str(),
                                browser_instance = %instance.instance_id,
                                attempt = live.scan_denied,
                                "browser socket scan denied repeatedly"
                            );
                            instance.record_latch(Reason::ConfinementUnverified);
                            Err((Reason::ConfinementUnverified, false))
                        } else {
                            Ok(())
                        }
                    }
                }
                Err(Recheck::Stop(reason)) => Err((reason, true)),
            }
        };
        match outcome {
            Ok(()) => Ok(()),
            Err((reason, false)) => {
                instance.cancel_copy();
                Err(reason)
            }
            Err((reason, true)) => {
                if torn_down_by_stop(instance) {
                    return Ok(());
                }
                latch_forced(instance, reason);
                Err(reason)
            }
        }
    }
}

pub(super) fn require_live_floor(instance: &Instance) -> Result<(), Reason> {
    if let Some(reason) = instance.latched_reason() {
        return Err(reason);
    }
    if !browser_floor_permits(instance.policy_variant, instance.network) {
        latch_forced(instance, Reason::ConfinementUnverified);
        return Err(Reason::ConfinementUnverified);
    }
    Ok(())
}

struct FloorConfinementCheck {
    verified: verify::Verified,
    plan: Arc<MachineBrowserRuntimePlan>,
    bootstrap: String,
    sealed: String,
}

impl BrowserManager {
    fn floor_confinement_snapshot(&self, instance: &Instance) -> Option<FloorConfinementCheck> {
        #[cfg(test)]
        let trusted = self
            .trust_confinement
            .load(std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let trusted = false;
        if !crate::machine_floor::configured()
            || instance.policy_variant.unwrap_or(PolicyVariant::Default) == PolicyVariant::Guarded
            || trusted
        {
            return None;
        }
        let (bootstrap, sealed) = confinement_labels(instance.network);
        Some(FloorConfinementCheck {
            verified: instance.live.lock().verified.clone(),
            plan: Arc::clone(&instance.plan),
            bootstrap,
            sealed,
        })
    }
}

fn verify_floor_confinement(
    instance_id: &str,
    cgroup_dir: &Path,
    check: &FloorConfinementCheck,
) -> Result<(), Recheck> {
    if let Err(unmet) = host::check(&check.plan.contract.host_requirements, true) {
        tracing::warn!(
            browser_instance = %instance_id,
            detail = %unmet.0,
            "browser host confinement requirements no longer hold"
        );
        return Err(Recheck::Stop(Reason::ConfinementUnverified));
    }
    if let Err(violation) =
        verify::verify_live_labels(cgroup_dir, &check.verified, &check.bootstrap, &check.sealed)
    {
        tracing::warn!(
            browser_instance = %instance_id,
            detail = %violation,
            "browser live AppArmor label verification failed"
        );
        return Err(Recheck::Stop(Reason::ConfinementUnverified));
    }
    Ok(())
}

/// Why a confinement recheck did not pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recheck {
    /// A finding: the instance must stop for this reason.
    Stop(Reason),
    /// Only the ptrace access check denied some evidence: unverified, so
    /// an operation is refused, but nothing was found.
    Unverified,
}

/// Whether a failed recheck only observed a deliberate stop's teardown: the
/// instance is `Stopping` and its cgroup no longer holds any process (or is
/// gone), so missing tables, sockets or directories are not findings. A
/// listener in a still-populated cgroup is a finding whatever the phase.
pub(super) fn torn_down_by_stop(instance: &Instance) -> bool {
    if instance.live.lock().phase != Phase::Stopping {
        return false;
    }
    match unit::populated(&instance.cgroup_dir) {
        Ok(populated) => !populated,
        Err(error) => error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound),
    }
}

/// Latch a stop that must be forced (the first reason wins) and cancel any
/// running copy.
pub(super) fn latch_forced(instance: &Instance, reason: Reason) {
    instance.record_latch(reason);
    instance.cancel_copy();
}

/// Claim the instance's next counted periodic scan: `true` (and the
/// schedule advanced) when one is due. The supervisor and every stop
/// waiting for a copy share this one schedule, so concurrent callers
/// never consume denial attempts faster than the retry interval.
pub(super) fn claim_scan(instance: &Instance, now: Instant) -> bool {
    let mut live = instance.live.lock();
    if live.last_scan + SOCKET_SCAN_INTERVAL <= now {
        live.last_scan = now;
        true
    } else {
        false
    }
}

/// Consecutive denied periodic scans tolerated before the instance stops.
const SCAN_DENIED_LIMIT: u8 = 3;
/// How soon a denied scan is repeated.
const SCAN_DENIED_RETRY: Duration = Duration::from_secs(1);

/// An idle stop abandoned because the instance was used while it waited.
#[derive(Debug)]
pub(super) struct IdleRenewed;

/// Whether the instance is still in the detached interval that began at
/// `since` and that interval still exceeds the hibernation grace: an attach
/// (and any later detach) replaces `detached_since`, and `Stopping` or
/// `Attached` are not idle. Evaluated under the lifecycle lock and the live
/// lock the grace stop changes the phase under.
pub(super) fn still_idle(live: &Live, hibernate_after: Duration, since: Instant) -> bool {
    live.phase == Phase::Detached
        && live.attachment.is_none()
        && live.detached_since == Some(since)
        && since + hibernate_after <= Instant::now()
}

/// Detach the attachment whose lease was seen expired, re-checked under the
/// live lock: only an attached instance whose current attachment is still
/// that one and still expired is detached. A stop that began meanwhile (and
/// took the attachment), a renewal or a takeover leaves everything as it is,
/// and `Stopping` never goes back to `Detached`. `true` when it detached.
pub(super) fn expire_attachment(instance: &Instance, attachment_id: &str, now: Instant) -> bool {
    let mut live = instance.live.lock();
    let still_expired = live.phase == Phase::Attached
        && live.attachment.as_ref().is_some_and(|attachment| {
            attachment.id == attachment_id && attachment.lease_expires <= now
        });
    if !still_expired {
        return false;
    }
    if let Some(attachment) = live.attachment.take()
        && let Some(stream) = attachment.stream
    {
        stream.cancel();
    }
    live.phase = Phase::Detached;
    live.detached_since = Some(now);
    true
}

const STEP: u64 = 256 << 20;

fn growth_step(
    ledger: &'static Ledger,
    settings: &Settings,
    budget: u64,
    dir: &Path,
    headroom: fn() -> Option<u64>,
) -> Option<crate::launch_ledger::Reservation> {
    if budget.checked_add(STEP)? > settings.memory_max {
        return None;
    }
    let used = crate::launch_ledger::charged_bytes(dir)?;
    // An adopted unit may have started with a different high watermark.
    let high = std::fs::read_to_string(dir.join("memory.high"))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    if used.saturating_add(128 << 20) < high
        || admitted_limits(settings, budget + STEP).memory_high < high
    {
        return None;
    }
    ledger
        .try_reserve(STEP, STEP, settings.session_reserve, headroom)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_failures_back_off_and_limit_warnings_until_success() {
        let mut retry = GrowthRetry::default();
        let mut now = Instant::now();
        for delay in [5, 10, 20, 40, 60, 60] {
            assert!(retry.ready(now));
            assert_eq!(retry.failed(now), delay == 5 || delay == 60);
            now += Duration::from_secs(delay);
            assert!(!retry.ready(now - Duration::from_millis(1)));
        }
        assert!(retry.failed(now));
        retry.succeeded();
        assert!(retry.ready(now));
        assert!(retry.failed(now));
        assert!(retry.ready(now + Duration::from_secs(5)));
    }

    #[test]
    fn budget_grows_in_reserved_steps_and_never_past_session_reserve() {
        static MEMORY: Ledger = Ledger::new();
        let settings = Settings {
            memory_initial: 1 << 30,
            session_reserve: 2 << 30,
            ..Settings::from_config(None)
        };
        let dir = tempfile::tempdir().unwrap();
        let mut budget = MEMORY.force(settings.memory_initial);
        budget.charge_to(dir.path());
        let step = |bytes, sample| growth_step(&MEMORY, &settings, bytes, dir.path(), sample);
        let current = |mib: u64| {
            std::fs::write(dir.path().join("memory.current"), (mib << 20).to_string()).unwrap()
        };
        std::fs::write(dir.path().join("memory.high"), (896 << 20).to_string()).unwrap();
        current(800);
        std::fs::write(
            dir.path().join("memory.stat"),
            format!("inactive_file {}", 64 << 20),
        )
        .unwrap();
        assert!(step(budget.bytes(), || Some(8 << 30)).is_none());
        current(832);
        assert!(step(budget.bytes(), || None).is_none());
        assert!(step(budget.bytes(), || Some((2560 << 20) - 1)).is_none());
        let held = step(budget.bytes(), || Some(2560 << 20)).unwrap();
        assert_eq!(MEMORY.reserved_bytes(), 512 << 20);
        drop(held);
        assert_eq!(MEMORY.reserved_bytes(), 256 << 20);
        budget.absorb(step(budget.bytes(), || Some(2560 << 20)).unwrap());
        assert_eq!(budget.bytes(), 1280 << 20);
        assert_eq!(MEMORY.reserved_bytes(), 512 << 20);
        current(1600);
        assert!(step(settings.memory_max - 1, || Some(8 << 30)).is_none());
        drop(budget);
        assert_eq!(MEMORY.reserved_bytes(), 0);
    }
}
