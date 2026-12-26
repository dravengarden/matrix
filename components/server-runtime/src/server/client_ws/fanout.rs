//! The per-client fan-out task: broadcast events and direct product-auth
//! updates to one WebSocket, app-level heartbeats, product-auth revalidation,
//! and active-client capacity lease heartbeats.

use super::*;

/// Ordered per-connection session projection for legacy clients that do not
/// negotiate `session_deltas=1`. Folds sequenced session deltas AND version-
/// gated `"title"` / `"order"` `SyncPatch`es so synthesized `Outbound::Sessions`
/// frames stay ordered without reading live Hub state or regressing to stale
/// titles/ordering.
#[derive(Clone, Debug, Default)]
pub(crate) struct LegacySessionTracker {
    sessions: Vec<crate::core::SessionMeta>,
    title_version: u64,
    order_version: u64,
}

impl LegacySessionTracker {
    pub(crate) fn from_bootstrap(
        bootstrap: &[Outbound],
        supports_session_deltas: bool,
    ) -> Option<Self> {
        if supports_session_deltas {
            return None;
        }
        let sessions = bootstrap.iter().find_map(|message| match message {
            Outbound::Sessions { sessions } => Some(sessions.clone()),
            _ => None,
        })?;
        let mut tracker = Self {
            sessions,
            title_version: 0,
            order_version: 0,
        };
        for message in bootstrap {
            if let Outbound::SyncPatch {
                state,
                version,
                resync,
                value,
                ..
            } = message
            {
                tracker.apply_sync_patch(state, *version, *resync, value);
            }
        }
        Some(tracker)
    }

    fn apply_sync_patch(
        &mut self,
        state: &str,
        version: u64,
        resync: bool,
        value: &serde_json::Value,
    ) {
        match state {
            "title" => {
                if version < self.title_version || (version == self.title_version && !resync) {
                    return;
                }
                let Some(titles) = value.as_object() else {
                    return;
                };
                self.title_version = version;
                for meta in &mut self.sessions {
                    if let Some(title) = titles.get(&meta.id).and_then(serde_json::Value::as_str) {
                        meta.title = title.to_owned();
                    }
                }
            }
            "order" => {
                if version < self.order_version || (version == self.order_version && !resync) {
                    return;
                }
                let Some(entries) = value.as_array() else {
                    return;
                };
                self.order_version = version;
                let submitted: Vec<String> = entries
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect();
                let current_ids: Vec<String> =
                    self.sessions.iter().map(|meta| meta.id.clone()).collect();
                let merged = crate::core::merge_session_order(&current_ids, &submitted);
                let mut by_id: HashMap<String, crate::core::SessionMeta> = self
                    .sessions
                    .drain(..)
                    .map(|meta| (meta.id.clone(), meta))
                    .collect();
                for id in merged {
                    if let Some(meta) = by_id.remove(&id) {
                        self.sessions.push(meta);
                    }
                }
            }
            _ => {}
        }
    }

    fn apply_sessions(
        &mut self,
        principal: &ProductPrincipal,
        sessions: &[crate::core::SessionMeta],
    ) -> Vec<crate::core::SessionMeta> {
        let filtered: Vec<_> = sessions
            .iter()
            .filter(|meta| {
                meta.execution_binding
                    .as_ref()
                    .is_none_or(|b| b.automation_run().is_none())
                    && matrix_server_auth::server::principal_can_see_session_meta(principal, meta)
            })
            .cloned()
            .collect();
        self.sessions = filtered.clone();
        filtered
    }

    fn upsert(&mut self, session: crate::core::SessionMeta) -> Vec<crate::core::SessionMeta> {
        if let Some(existing) = self.sessions.iter_mut().find(|meta| meta.id == session.id) {
            *existing = session;
        } else {
            self.sessions.push(session);
        }
        self.sessions.clone()
    }

    fn remove(&mut self, session_id: &str) -> Vec<crate::core::SessionMeta> {
        self.sessions.retain(|meta| meta.id != session_id);
        self.sessions.clone()
    }
}

/// Identity and capacity lease state the fan-out task revalidates while the
/// client is connected.
pub struct ClientFanout {
    pub state: Arc<AppState>,
    pub principal: ProductPrincipal,
    pub supports_session_deltas: bool,
    pub bootstrap_sessions_seq: u64,
    pub legacy_sessions: Option<LegacySessionTracker>,
    pub via_cookie: bool,
    pub cookie: Option<String>,
    pub bearer: Option<String>,
    pub device: Option<crate::client_auth::DeviceAccessIdentity>,
    pub initial_auth_deadline_ms: Option<i64>,
    pub capacity_store: Option<Store>,
    pub capacity_runtime: Arc<ActiveCapacityRuntime>,
    pub capacity_client_id: String,
    pub capacity_fencing_token: Option<(i64, i64)>,
    pub capacity_lease_ms: i64,
    pub capacity_heartbeat_ms: i64,
    pub capacity_channel_limit: u32,
}

pub(super) fn auth_close(unavailable: bool) -> Message {
    if unavailable {
        retry_close("auth_unavailable")
    } else {
        ws_close_auth_required()
    }
}

fn retry_close(reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code: 1013,
        reason: reason.into(),
    }))
}

pub(super) async fn auth_snapshot(
    state: &AppState,
    token: &str,
) -> anyhow::Result<Option<ProductAuthSessionSnapshot>> {
    matrix_server_auth::server::try_product_auth_session_message_for(
        state.store.as_ref(),
        &state.hub,
        &state.product_authentication,
        token,
    )
    .await
}

fn renewal_delay(result: anyhow::Result<bool>, heartbeat: i64) -> Option<i64> {
    match result {
        Ok(true) => Some(heartbeat),
        Ok(false) => None,
        Err(error) => {
            tracing::warn!(%error,"retrying active-client heartbeat");
            Some(heartbeat.min(5000))
        }
    }
}

// This future stays pinned across socket traffic. Dropping the socket
// cancels renewal, including any pending pool checkout.
async fn maintain_capacity(
    store: Option<&Store>,
    runtime: &ActiveCapacityRuntime,
    client: &str,
    lease: Option<(i64, i64)>,
    lease_ms: i64,
    heartbeat: i64,
) {
    let Some((token, mut expires)) = lease else {
        return std::future::pending().await;
    };
    let Some(store) = store else { return };
    let heartbeat = heartbeat.max(1000);
    let mut delay = heartbeat;
    let margin = (lease_ms / 10).clamp(1, 5000);
    use std::time::Duration;
    loop {
        let until = product_auth_deadline_instant(expires.saturating_sub(margin));
        let tick = tokio::time::sleep(Duration::from_millis(delay as u64));
        tokio::pin!(tick);
        let renew = async {
            tokio::select! {
                ()=&mut tick=>{}
                ()=runtime.changed.notified()=>{
                    // Coalesce notifications and stagger independent sockets.
                    let jitter=100+rand::random::<u64>()%900;
                    tokio::select! {
                        ()=&mut tick=>{}
                        ()=tokio::time::sleep(Duration::from_millis(jitter))=>{}
                    }
                }
            }
            let now = auth_now_ms();
            let result = store
                .heartbeat_active_client(client, token, now, lease_ms)
                .await;
            if matches!(result, Ok(true)) {
                expires = now.saturating_add(lease_ms);
            }
            renewal_delay(result, heartbeat)
        };
        let Ok(Some(next)) = tokio::time::timeout_at(until, renew).await else {
            return;
        };
        delay = next;
    }
}

async fn close_lagged(sink: &mut (impl futures::Sink<Message> + Unpin), dropped: u64) {
    tracing::warn!(dropped, "WS client lagged; closing to force a resync");
    let _ = tokio::time::timeout(
        WEBSOCKET_FRAME_SEND_TIMEOUT,
        sink.send(retry_close("resync")),
    )
    .await;
}

async fn validate_connection(
    fanout: &ClientFanout,
) -> anyhow::Result<(bool, Option<ProductAuthSessionSnapshot>)> {
    if fanout.via_cookie {
        let Some(token) = fanout.cookie.as_deref() else {
            return Ok((false, None));
        };
        let snapshot = auth_snapshot(&fanout.state, token).await?;
        let valid = snapshot
            .as_ref()
            .is_some_and(|s| s.valid && s.user_id == fanout.principal.user_id);
        Ok((valid, snapshot))
    } else {
        let valid = principal_still_valid(
            &fanout.state,
            false,
            None,
            fanout.bearer.as_deref(),
            fanout.device.as_ref(),
            &fanout.principal,
        )
        .await?;
        Ok((valid, None))
    }
}

async fn revalidate(
    fanout: &ClientFanout,
) -> anyhow::Result<(bool, Option<ProductAuthSessionSnapshot>)> {
    match validate_connection(fanout).await {
        Err(error) => {
            tracing::warn!(%error,"retrying WebSocket authentication read");
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            validate_connection(fanout).await
        }
        valid => valid,
    }
}

#[tokio::test]
async fn client_ws_lease_errors_retry_and_lag_requires_clean_resync() {
    assert_eq!(
        renewal_delay(Err(anyhow::anyhow!("busy")), 30_000),
        Some(5000)
    );
    assert_eq!(renewal_delay(Ok(false), 30_000), None);
    let (mut sink, mut messages) = futures::channel::mpsc::channel(1);
    close_lagged(&mut sink, 3).await;
    assert!(matches!(messages.next().await, Some(Message::Close(Some(frame))) if frame.code==1013));
    assert!(matches!(auth_close(true),Message::Close(Some(frame)) if frame.code==1013));
}

// Fan-out task: broadcast events -> this socket, plus a periodic app-level
// heartbeat (Outbound::Ping) so a client can detect a HALF-OPEN socket that
// never fires `onclose` (see Outbound::Ping). Per-client interval - a failed
// heartbeat send reaps a dead client here too.
pub async fn run_client_fanout(
    fanout: ClientFanout,
    mut sink: futures::stream::SplitSink<WebSocket, Message>,
    mut rx: tokio::sync::broadcast::Receiver<Arc<FanoutFrame>>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    mut direct_rx: tokio::sync::mpsc::UnboundedReceiver<
        anyhow::Result<Option<ProductAuthSessionSnapshot>>,
    >,
    mut probe_rx: tokio::sync::mpsc::Receiver<u64>,
    mut error_rx: tokio::sync::mpsc::Receiver<String>,
) {
    let mut fanout = fanout;
    let mut legacy_sessions = fanout.legacy_sessions.take();
    // While authorization is uncertain pause outbound product data. Keep
    // servicing validated probes, lease deadlines and shutdown independently.
    let mut checking = false;
    let mut ping = false;
    let validation = revalidate(&fanout);
    tokio::pin!(validation);
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    let capacity = maintain_capacity(
        fanout.capacity_store.as_ref(),
        &fanout.capacity_runtime,
        &fanout.capacity_client_id,
        fanout.capacity_fencing_token,
        fanout.capacity_lease_ms,
        fanout.capacity_heartbeat_ms,
    );
    tokio::pin!(capacity);
    let auth_deadline = tokio::time::sleep_until(product_auth_deadline_instant(
        fanout.initial_auth_deadline_ms.unwrap_or(i64::MAX),
    ));
    tokio::pin!(auth_deadline);
    // The first tick fires immediately; consume it so the first ping waits a
    // full interval (the connect snapshot is fresh traffic already).
    heartbeat.tick().await;

    loop {
        tokio::select! {
            Some(nonce) = probe_rx.recv() => {
                if send_json(&mut sink, &Outbound::ConnectionProbe { nonce }).await.is_err() {
                    break;
                }
            }
            Some(message) = error_rx.recv(), if !checking => {
                let error = Outbound::Error { session_id: None, message };
                if send_json(&mut sink, &error).await.is_err() {
                    break;
                }
            }
            Some(update) = direct_rx.recv() => {
                let Ok(Some(snapshot)) = update else {
                    let _ = sink.send(auth_close(update.is_err())).await;
                    break;
                };
                if send_json(&mut sink, &snapshot.message).await.is_err() {
                        break;
                }
                if !snapshot.valid || snapshot.user_id != fanout.principal.user_id {
                    let _ = sink.send(ws_close_auth_required()).await;
                    break;
                }
                auth_deadline
                    .as_mut()
                    .reset(product_auth_deadline_instant(snapshot.next_due_at_ms));
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            () = &mut capacity => {
                let message = active_capacity_message(
                    "lost", None, None, Some(fanout.capacity_heartbeat_ms), None, fanout.capacity_channel_limit,
                );
                let _ = send_json(&mut sink, &message).await;
                let _ = sink.send(ws_close_capacity_required()).await;
                fanout.capacity_runtime.notify_changed();
                break;
            }
            msg = rx.recv(), if !checking => match msg {
                Ok(msg) => {
                    if forward_fanout_frame(
                        &mut sink,
                        &fanout.state.hub,
                        &fanout.principal,
                        fanout.supports_session_deltas,
                        fanout.bootstrap_sessions_seq,
                        &mut legacy_sessions,
                        msg.as_ref(),
                    )
                    .await
                    .is_err()
                    {
                        break;
                    }
                }
                // Lagged: a slow client (mobile/5G, or backgrounded) fell
                // >1024 events behind, so the broadcast DROPPED events for it.
                // Its timeline is now permanently inconsistent — e.g. it missed
                // the tool_call_update that completed a tool, so the UI shows a
                // stuck "pending" tool / "working" spinner on an idle session
                // (the observed bug). Continuing would keep serving newer events
                // over that hole forever. Instead CLOSE the socket: the client
                // reconnects and rebuilds a consistent state from a fresh
                // snapshot (the connect path re-sends sessions + snapshots).
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    close_lagged(&mut sink,n).await;
                    break;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            due = async {
                tokio::select! {
                    _ = &mut auth_deadline, if fanout.via_cookie => true,
                    _ = heartbeat.tick() => false,
                }
            }, if !checking => {
                checking = true;
                ping = !due;
                validation.set(revalidate(&fanout));
            }
            result = &mut validation, if checking => {
                checking = false;
                let Ok((valid,snapshot)) = result else {
                    let _ = sink.send(auth_close(true)).await;
                    break;
                };
                if let Some(snapshot) = snapshot {
                    if send_json(&mut sink, &snapshot.message).await.is_err() {
                        break;
                    }
                    auth_deadline.as_mut().reset(product_auth_deadline_instant(snapshot.next_due_at_ms));
                }
                if !valid {
                    let _ = sink.send(ws_close_auth_required()).await;
                    break;
                }
                if ping && send_json(&mut sink, &Outbound::Ping).await.is_err() {
                    break;
                }
            }
        }
    }
}

pub(crate) enum FanoutDelivery<'a> {
    Skip,
    Shared(&'a FanoutFrame),
    Owned(Box<Outbound>),
}

/// Resolve how one broadcast `FanoutFrame` reaches a connected WebSocket:
/// skips frames already covered by the connect bootstrap watermark, enforces
/// per-session owner visibility (including on `SessionRemoved`), reuses the
/// shared pre-serialized delta for opted-in clients, and applies deltas plus
/// title/order `SyncPatch`es in sequence onto a per-connection tracker seeded
/// from bootstrap for legacy clients (never querying live Hub state out of order).
pub(crate) fn resolve_fanout_delivery<'a>(
    hub: &Hub,
    principal: &ProductPrincipal,
    supports_session_deltas: bool,
    bootstrap_sessions_seq: u64,
    legacy_sessions: &mut Option<LegacySessionTracker>,
    frame: &'a FanoutFrame,
) -> FanoutDelivery<'a> {
    if frame
        .sessions_seq()
        .is_some_and(|seq| seq <= bootstrap_sessions_seq)
    {
        return FanoutDelivery::Skip;
    }
    match frame.outbound() {
        Outbound::SyncPatch {
            state,
            version,
            resync,
            value,
            ..
        } => {
            if let Some(tracker) = legacy_sessions.as_mut() {
                tracker.apply_sync_patch(state, *version, *resync, value);
            }
        }
        Outbound::Sessions { sessions } => {
            if let Some(tracker) = legacy_sessions.as_mut() {
                let filtered = tracker.apply_sessions(principal, sessions);
                return if fanout_sends_shared_frame(principal, frame.outbound()) {
                    FanoutDelivery::Shared(frame)
                } else {
                    FanoutDelivery::Owned(Box::new(Outbound::Sessions { sessions: filtered }))
                };
            }
        }
        Outbound::SessionUpdated { session } => {
            if session
                .execution_binding
                .as_ref()
                .is_some_and(|b| b.automation_run().is_some())
                || !matrix_server_auth::server::principal_can_see_session_meta(principal, session)
            {
                return FanoutDelivery::Skip;
            }
            if supports_session_deltas {
                // Single-session frames carry no other user's metadata; once
                // visibility passes, reuse the cached serialized JSON directly.
                return FanoutDelivery::Shared(frame);
            }
            let sessions = legacy_sessions
                .get_or_insert_with(LegacySessionTracker::default)
                .upsert((**session).clone());
            return FanoutDelivery::Owned(Box::new(Outbound::Sessions { sessions }));
        }
        Outbound::Event { envelope } if hub.is_automation_run(&envelope.session_id) => {
            if !session_is_visible(hub, principal, &envelope.session_id) {
                return FanoutDelivery::Skip;
            }
            return FanoutDelivery::Shared(frame);
        }
        Outbound::Snapshot { session_id, .. }
        | Outbound::ConfigOptions { session_id, .. }
        | Outbound::CallApproval { session_id, .. }
        | Outbound::Error {
            session_id: Some(session_id),
            ..
        } if hub.is_automation_run(session_id) => {
            if !session_is_visible(hub, principal, session_id) {
                return FanoutDelivery::Skip;
            }
            return FanoutDelivery::Shared(frame);
        }
        Outbound::PeerWatchesUpdated { session_id } => {
            return if session_is_visible(hub, principal, session_id) {
                FanoutDelivery::Shared(frame)
            } else {
                FanoutDelivery::Skip
            };
        }
        Outbound::SessionRemoved { session_id } => {
            let visible = frame.session_owner().map_or_else(
                || principal.sees_every_session(),
                |owner| principal.can_see(owner),
            );
            if !visible {
                return FanoutDelivery::Skip;
            }
            if supports_session_deltas {
                return FanoutDelivery::Shared(frame);
            }
            let sessions = legacy_sessions
                .get_or_insert_with(LegacySessionTracker::default)
                .remove(session_id);
            return FanoutDelivery::Owned(Box::new(Outbound::Sessions { sessions }));
        }
        _ => {}
    }
    if fanout_sends_shared_frame(principal, frame.outbound()) {
        FanoutDelivery::Shared(frame)
    } else {
        let visible = visible_session_ids(hub, principal);
        project_outbound(hub, principal, &visible, frame.outbound().clone())
            .map_or(FanoutDelivery::Skip, |outbound| {
                FanoutDelivery::Owned(Box::new(outbound))
            })
    }
}

#[allow(clippy::result_unit_err)]
async fn forward_fanout_frame(
    sink: &mut futures::stream::SplitSink<WebSocket, Message>,
    hub: &Hub,
    principal: &ProductPrincipal,
    supports_session_deltas: bool,
    bootstrap_sessions_seq: u64,
    legacy_sessions: &mut Option<LegacySessionTracker>,
    frame: &FanoutFrame,
) -> Result<(), ()> {
    match resolve_fanout_delivery(
        hub,
        principal,
        supports_session_deltas,
        bootstrap_sessions_seq,
        legacy_sessions,
        frame,
    ) {
        FanoutDelivery::Skip => Ok(()),
        FanoutDelivery::Shared(frame) => send_frame(sink, frame).await,
        FanoutDelivery::Owned(projected) => send_json(sink, projected.as_ref()).await,
    }
}
