//! Viewer attachments: streams, leases, detach, resize and navigation.

use super::*;

impl BrowserManager {
    pub(super) async fn attach_viewer(
        self: &Arc<Self>,
        request_id: &str,
        reference: InstanceRef,
        attachment_id: String,
        stream_token: String,
        viewport: Viewport,
    ) -> StateEvent {
        let instance = match self.current(&reference) {
            Ok(instance) => instance,
            Err(event) => return (*event).with_request(request_id),
        };
        if let Err(reason) = supervision::require_live_floor(&instance) {
            return instance.state(Some(request_id.into())).with_reason(reason);
        }
        if !matches!(
            instance.live.lock().phase,
            Phase::Detached | Phase::Attached
        ) {
            return instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Busy);
        }
        match self.recheck(&instance) {
            Ok(()) => {}
            Err(Recheck::Stop(violation)) => {
                return self
                    .stop_instance(&instance, violation, StopMode::Forced, Some(request_id))
                    .await;
            }
            // Refused, not stopped: periodic supervision decides.
            Err(Recheck::Unverified) => {
                return instance
                    .state(Some(request_id.to_owned()))
                    .with_reason(Reason::Busy);
            }
        }
        let endpoint = match self
            .uplink
            .lock()
            .as_ref()
            .map(|uplink| uplink.endpoint.clone())
        {
            Some(endpoint) => endpoint,
            None => {
                return instance
                    .state(Some(request_id.to_owned()))
                    .with_reason(Reason::Failed);
            }
        };
        if let Some(event) = self
            .resize_for_attach(&instance, request_id, viewport)
            .await
        {
            return event;
        }
        if let Err(reason) = supervision::require_live_floor(&instance) {
            return instance
                .state(Some(request_id.to_owned()))
                .with_reason(reason);
        }
        let weak = Arc::downgrade(self);
        let end_instance = Arc::downgrade(&instance);
        let end_attachment = attachment_id.clone();
        let stream = Stream::start(
            endpoint,
            stream_token,
            instance
                .runtime_dir
                .join(crate::machine_browser::launcher::RFB_SOCKET),
            Box::new(move |end, _counters| {
                if let (Some(manager), Some(instance)) = (weak.upgrade(), end_instance.upgrade()) {
                    manager.stream_ended(&instance, &end_attachment, &end);
                }
            }),
        );
        // Held while the attachment is installed: a fenced navigation checks
        // its attachment under this lock, so it completes before a takeover
        // replaces the attachment or sees the replacement and is refused.
        let mut control = instance.control.lock().await;
        if let Err(reason) = supervision::require_live_floor(&instance) {
            drop(control);
            stream.cancel();
            return instance
                .state(Some(request_id.to_owned()))
                .with_reason(reason);
        }
        // The phase was read before the resize was awaited; a stop (reset,
        // revocation, hibernation) may have begun meanwhile. Every stop sets
        // `Stopping` and takes the attachment under this lock, so checking
        // here, where the attachment is installed, is atomic with it.
        let refused = {
            let mut live = instance.live.lock();
            if matches!(live.phase, Phase::Detached | Phase::Attached) {
                let replaced = live.attachment.take().map(|previous| {
                    if let Some(previous_stream) = previous.stream {
                        previous_stream.cancel();
                    }
                    previous.id
                });
                tracing::info!(event_name = signal_codes::SignalCode::BrowserViewerAttached.as_str(),
                    browser_instance = %instance.instance_id, browser_attachment = %attachment_id,
                    browser_request = %request_id,
                    browser_cause = if replaced.is_some() { "takeover" } else { "attach" },
                    width = viewport.width, height = viewport.height,
                    "browser viewer attached");
                live.attachment = Some(Attachment {
                    id: attachment_id.clone(),
                    lease_expires: Instant::now()
                        + Duration::from_millis(u64::try_from(LEASE_EXPIRY_MS).unwrap_or(30_000)),
                    stream: Some(stream),
                });
                live.phase = Phase::Attached;
                live.detached_since = None;
                None
            } else {
                Some(stream)
            }
        };
        if let Some(stream) = refused {
            drop(control);
            stream.cancel();
            return instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Busy);
        }
        if let Err(error) = control.attach(&attachment_id, COMMAND_TIMEOUT).await {
            tracing::debug!(%error, "launcher attach bookkeeping failed");
        }
        instance.state(Some(request_id.to_owned()))
    }

    async fn resize_for_attach(
        &self,
        instance: &Arc<Instance>,
        request_id: &str,
        viewport: Viewport,
    ) -> Option<StateEvent> {
        let current = instance.live.lock().geometry;
        if (current.width, current.height) == (viewport.width, viewport.height) {
            return None;
        }
        if !instance
            .settings
            .geometry_allowed(viewport.width, viewport.height)
        {
            self.send_result(
                request_id.to_owned(),
                false,
                Some("browser viewport exceeds this Device's bound".into()),
            );
            return Some(
                instance
                    .state(Some(request_id.to_owned()))
                    .with_reason(Reason::Failed),
            );
        }
        let resized = {
            let mut control = instance.control.lock().await;
            if let Err(reason) = supervision::require_live_floor(instance) {
                drop(control);
                return Some(
                    instance
                        .state(Some(request_id.to_owned()))
                        .with_reason(reason),
                );
            }
            control
                .resize(viewport.width, viewport.height, COMMAND_TIMEOUT)
                .await
        };
        match resized {
            Ok(()) => {
                instance.live.lock().geometry = Geometry {
                    width: viewport.width,
                    height: viewport.height,
                };
            }
            Err(error) => {
                tracing::warn!(%error, "browser resize at attach failed");
            }
        }
        None
    }

    pub(super) fn stream_ended(
        self: &Arc<Self>,
        instance: &Arc<Instance>,
        attachment_id: &str,
        end: &StreamEnd,
    ) {
        let detached = {
            let mut live = instance.live.lock();
            if live
                .attachment
                .as_ref()
                .is_some_and(|attachment| attachment.id == attachment_id)
            {
                live.attachment = None;
                if live.phase == Phase::Attached {
                    live.phase = Phase::Detached;
                    live.detached_since = Some(Instant::now());
                }
                true
            } else {
                false
            }
        };
        if detached {
            tracing::info!(event_name = signal_codes::SignalCode::BrowserViewerDetached.as_str(),
                browser_instance = %instance.instance_id, browser_attachment = %attachment_id,
                browser_cause = "stream_ended", browser_end = end.kind(), detail = ?end,
                "browser viewer detached");
            self.send_state(instance.state(None));
        }
    }

    pub(super) fn lease(
        &self,
        request_id: &str,
        reference: &InstanceRef,
        attachment_id: &str,
        expires_at_ms: i64,
    ) -> Option<StateEvent> {
        let instance = match self.current(reference) {
            Ok(instance) => instance,
            Err(event) => return Some((*event).with_request(request_id)),
        };
        if let Err(reason) = supervision::require_live_floor(&instance) {
            return Some(instance.state(Some(request_id.into())).with_reason(reason));
        }
        let now = Instant::now();
        let renewed = {
            let mut live = instance.live.lock();
            match live.attachment.as_mut() {
                // Expiry is monotonic: a late or stale renewal cannot resurrect.
                Some(attachment)
                    if attachment.id == attachment_id && attachment.lease_expires > now =>
                {
                    let bound = now
                        + Duration::from_millis(u64::try_from(LEASE_EXPIRY_MS).unwrap_or(30_000));
                    let requested = now
                        + Duration::from_millis(
                            u64::try_from(expires_at_ms.saturating_sub(unix_ms())).unwrap_or(0),
                        );
                    attachment.lease_expires = bound.min(requested).max(now);
                    true
                }
                _ => false,
            }
        };
        // `state` takes the live lock itself: the guard above is released.
        (!renewed).then(|| {
            instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Superseded)
        })
    }

    pub(super) fn detach(
        &self,
        request_id: &str,
        reference: &InstanceRef,
        attachment_id: &str,
    ) -> StateEvent {
        let instance = match self.current(reference) {
            Ok(instance) => instance,
            Err(event) => return (*event).with_request(request_id),
        };
        let mut live = instance.live.lock();
        if live
            .attachment
            .as_ref()
            .is_some_and(|attachment| attachment.id == attachment_id)
        {
            if let Some(attachment) = live.attachment.take()
                && let Some(stream) = attachment.stream
            {
                stream.cancel();
            }
            live.phase = Phase::Detached;
            live.detached_since = Some(Instant::now());
            drop(live);
            tracing::info!(event_name = signal_codes::SignalCode::BrowserViewerDetached.as_str(),
                browser_instance = %instance.instance_id, browser_attachment = %attachment_id,
                browser_request = %request_id, browser_cause = "detach", "browser viewer detached");
            return instance.state(Some(request_id.to_owned()));
        }
        drop(live);
        instance
            .state(Some(request_id.to_owned()))
            .with_reason(Reason::Superseded)
    }

    pub(super) async fn resize(
        self: &Arc<Self>,
        request_id: &str,
        reference: &InstanceRef,
        attachment_id: &str,
        width: u32,
        height: u32,
    ) -> StateEvent {
        let instance = match self.current(reference) {
            Ok(instance) => instance,
            Err(event) => return (*event).with_request(request_id),
        };
        let superseded = |instance: &Instance| {
            instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Superseded)
        };
        if !instance.live.lock().holds(attachment_id, Instant::now()) {
            return superseded(&instance);
        }
        if !instance.settings.geometry_allowed(width, height) {
            self.send_result(
                request_id.to_owned(),
                false,
                Some("browser geometry exceeds this Device's bound".into()),
            );
            return instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Failed);
        }
        match self.recheck(&instance) {
            Ok(()) => {}
            Err(Recheck::Stop(violation)) => {
                return self
                    .stop_instance(&instance, violation, StopMode::Forced, Some(request_id))
                    .await;
            }
            // Refused, not stopped: periodic supervision decides.
            Err(Recheck::Unverified) => {
                return instance
                    .state(Some(request_id.to_owned()))
                    .with_reason(Reason::Busy);
            }
        }
        let resized = {
            let mut control = instance.control.lock().await;
            if let Err(reason) = supervision::require_live_floor(&instance) {
                drop(control);
                return self
                    .stop_instance(&instance, reason, StopMode::Forced, Some(request_id))
                    .await;
            }
            // The control connection may have been held by a snapshot or a
            // navigation meanwhile: a takeover, a detach, a stop or the
            // lease's expiry ends this attachment's authority over the
            // geometry. Rechecked under the live lock, released before the
            // command is awaited; the control lock held from here on orders
            // this resize before any later one.
            if !instance.live.lock().holds(attachment_id, Instant::now()) {
                drop(control);
                return superseded(&instance);
            }
            control.resize(width, height, COMMAND_TIMEOUT).await
        };
        match resized {
            Ok(()) => {
                instance.live.lock().geometry = Geometry { width, height };
                instance.state(Some(request_id.to_owned()))
            }
            Err(error) => {
                tracing::warn!(%error, "browser resize failed");
                instance
                    .state(Some(request_id.to_owned()))
                    .with_reason(Reason::Failed)
            }
        }
    }

    pub(super) async fn navigate(
        self: &Arc<Self>,
        request_id: &str,
        reference: &InstanceRef,
        url: &str,
        attachment_id: Option<&str>,
    ) -> Result<StateEvent, String> {
        let instance = match self.current(reference) {
            Ok(instance) => instance,
            Err(event) => return Ok((*event).with_request(request_id)),
        };
        match self.navigate_checked(&instance, url, attachment_id).await {
            Ok(()) => Ok(instance.state(Some(request_id.to_owned()))),
            Err(Navigation::Superseded) => Ok(instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Superseded)),
            Err(Navigation::Violation(reason)) => Ok(self
                .stop_instance(&instance, reason, StopMode::Forced, Some(request_id))
                .await),
            Err(Navigation::Rejected) => Ok(instance
                .state(Some(request_id.to_owned()))
                .with_reason(Reason::Failed)),
        }
    }

    /// Full confinement verification, then navigation. A violation is
    /// returned, never acted on here, so a caller holding the account
    /// lifecycle lock stops through `stop_locked` and every other caller
    /// through `stop_instance`. A navigation the launcher rejects or does
    /// not answer in time is [`Navigation::Rejected`]: the browser keeps
    /// running (still verified) but shows a blank or earlier page, so a
    /// caller answering a command reports `failed`; a later navigation may
    /// succeed.
    ///
    /// A snapshot copy binds `/mnt/publish` in the instance's mount
    /// namespace, which verification rightly rejects. So no copy runs while
    /// this verifies and navigates: new copies are refused, and a running
    /// one is awaited (or cancelled when it overruns). A caller holding the
    /// lifecycle lock must quiesce copies before taking it (a running copy
    /// needs the lock to publish).
    ///
    /// Liveness is checked under the instance's navigation lock: a
    /// navigation for an instance that began stopping, or whose earlier
    /// navigation is unsettled, is [`Navigation::Superseded`] and never
    /// reaches the launcher.
    ///
    /// With `attachment_id`, the navigation is also [`Navigation::Superseded`]
    /// unless that attachment is the instance's current one. It is rechecked
    /// under the control lock, which a takeover holds while it installs its
    /// attachment, so the URL never reaches a replacement viewer's page.
    pub(super) async fn navigate_checked(
        &self,
        instance: &Arc<Instance>,
        url: &str,
        attachment_id: Option<&str>,
    ) -> Result<(), Navigation> {
        if !browser_floor_permits(instance.policy_variant, instance.network) {
            return Err(Navigation::Violation(Reason::ConfinementUnverified));
        }
        let held = |instance: &Instance| {
            let live = instance.live.lock();
            live.navigable()
                && attachment_id.is_none_or(|attachment| live.holds(attachment, Instant::now()))
        };
        let _copies = self.quiesce_copies(instance).await;
        let _navigation = instance.navigation.lock().await;
        if !held(instance) {
            return Err(Navigation::Superseded);
        }
        #[cfg(test)]
        let trusted = self
            .trust_confinement
            .load(std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let trusted = false;
        if !trusted {
            let (bootstrap, sealed) = confinement_labels(instance.network);
            let supervisor = instance.live.lock().verified.supervisor.pid;
            let verified = verify::verify(
                &self.expectations(instance, supervisor, &bootstrap, &sealed),
                &instance.report,
            )
            .map_err(|violation| {
                tracing::warn!(detail = %violation, "browser confinement failed before navigation");
                Navigation::Violation(Reason::ConfinementUnverified)
            })?;
            instance.live.lock().verified = verified;
        }
        let navigated = {
            let mut control = instance.control.lock().await;
            if let Err(reason) = supervision::require_live_floor(instance) {
                return Err(Navigation::Violation(reason));
            }
            if !held(instance) {
                return Err(Navigation::Superseded);
            }
            control.navigate(url, NAVIGATE_TIMEOUT).await
        };
        if let Err(error) = &navigated
            && error.downcast_ref::<LauncherRefusal>().is_none()
        {
            // No reply: the helper may still navigate later. The instance is
            // not reused.
            tracing::warn!(%error, instance = %instance.instance_id, "browser navigation outcome unknown");
            // Fenced before the navigation lock is released, so a waiting
            // navigation sees it; the caller then stops the instance.
            instance.live.lock().navigation_unsettled = true;
            return Err(Navigation::Violation(Reason::Failed));
        }
        if let Err(error) = navigated {
            tracing::warn!(%error, instance = %instance.instance_id, "browser navigation failed");
            return Err(Navigation::Rejected);
        }
        Ok(())
    }
}

/// Why [`BrowserManager::navigate_checked`] did not navigate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Navigation {
    /// Confinement failed before the navigation, or the launcher never
    /// answered it (its effect is unsettled): the instance must stop.
    Violation(Reason),
    /// The launcher answered with a refusal (its helper ended or was
    /// killed); the instance is intact and a later navigation may succeed.
    Rejected,
    /// The instance is stopping, or an earlier navigation is unsettled:
    /// nothing was sent.
    Superseded,
}

impl Live {
    /// Whether the instance may navigate: it is running and no earlier navigation's effect is still unsettled.
    pub(super) fn navigable(&self) -> bool {
        matches!(self.phase, Phase::Detached | Phase::Attached) && !self.navigation_unsettled
    }

    /// Whether `attachment_id` is the instance's current, unexpired
    /// attachment of an attached instance: the authority a viewer command
    /// such as resize acts under.
    pub(super) fn holds(&self, attachment_id: &str, now: Instant) -> bool {
        self.phase == Phase::Attached
            && self.attachment.as_ref().is_some_and(|attachment| {
                attachment.id == attachment_id && attachment.lease_expires > now
            })
    }
}
