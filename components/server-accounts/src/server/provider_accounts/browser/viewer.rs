//! The viewer's WebSocket (`GET .../browser/stream`): a product route with
//! the owner, Origin and account checks, continuing authorization exactly
//! like `/ws`, paired with the Machine's half of the stream by a one-time
//! token. Binary frames are relayed verbatim both ways and never inspected;
//! text frames carry only the viewer's lease renewals and resize requests.

use super::super::super::*;
use super::coordinator::Pairing;
use crate::machine_protocol::machine_browser::{
    Command, InstanceRef, LEASE_EXPIRY_MS, MAX_FRAME_BYTES, State as BrowserState, StateEvent,
    Viewport,
};
use crate::provider_account::ProviderAccountId;
use serde_json::json;

/// Subprotocol the viewer must offer; the device proof travels beside it.
pub const SUBPROTOCOL: &str = "cowboy-browser-v1";
const ATTACH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);
const FRAME_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(25);
/// How long the close handshake of the Machine's half may take.
const MACHINE_CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewerQuery {
    #[serde(default)]
    takeover: bool,
    /// The Machine and instance the viewer was shown (an open's answer or
    /// the state read); the stream attaches to exactly that instance.
    machine_id: String,
    instance_id: String,
    incarnation: u64,
    width: u32,
    height: u32,
    scale: u8,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ViewerControl {
    Lease,
    Resize { width: u32, height: u32 },
}

pub(crate) fn offers_protocol(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .any(|value| {
            value
                .to_str()
                .is_ok_and(|value| value.split(',').any(|token| token.trim() == SUBPROTOCOL))
        })
}

pub(crate) fn refuse(code: &'static str) -> Response {
    let status = match code {
        "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "account_unavailable" => StatusCode::NOT_FOUND,
        "invalid_viewport" => StatusCode::BAD_REQUEST,
        _ => StatusCode::CONFLICT,
    };
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Query(query): Query<ViewerQuery>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if auth
        .device_identity
        .as_ref()
        .is_some_and(crate::client_auth::DeviceAccessIdentity::is_automation)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let principal = match crate::server::authorize_ws_upgrade(
        &headers,
        peer,
        &state.public_origins,
        Some(auth.principal.clone()),
    ) {
        Ok(principal) => principal,
        Err(status) => return status.into_response(),
    };
    if !offers_protocol(&headers) {
        return StatusCode::UPGRADE_REQUIRED.into_response();
    }
    let viewport = Viewport {
        width: query.width,
        height: query.height,
        scale: query.scale,
    };
    if viewport.validate().is_err() {
        return refuse("invalid_viewport");
    }
    let shown = InstanceRef {
        account_id: account.clone(),
        instance_id: query.instance_id,
        incarnation: query.incarnation,
    };
    let (resolved, attached) = match attach(
        &state,
        &principal.user_id,
        &account,
        (&query.machine_id, &shown),
        viewport,
        query.takeover,
    )
    .await
    {
        Ok(attached) => attached,
        Err(code) => return refuse(code),
    };
    let initial = json!(resolved.present(&attached.event));
    let subject = AccountSubject {
        account,
        key: attached.key.clone(),
        instance: attached.instance.clone(),
    };
    serve_upgrade(
        ws,
        state,
        (Box::new(subject), initial),
        attached,
        (principal, &headers, auth.device_identity),
    )
}

/// What a viewer stream shows and how its continuing admission is checked:
/// a member's account browser (`AccountSubject`) or another browser
/// identity. The relay, leases, resize and continuing authorization are the
/// same for every subject; only these checks differ.
pub trait ViewerSubject: Send + Sync + 'static {
    /// The Machine browser key the viewer is attached to.
    fn key(&self) -> &ProviderAccountId;
    /// A state event as the viewer is shown it (never naming a key the
    /// client must not see).
    fn present(&self, event: &StateEvent) -> serde_json::Value;
    /// Still admitted to view this browser over `connection`; `Err` carries
    /// the refusal code the viewer is told.
    fn still_admitted<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        owner: &'a str,
        connection: &'a crate::machine_control::ConnectionToken,
    ) -> futures::future::BoxFuture<'a, Result<(), &'static str>>;
    /// The Service gate, checked on every relayed frame; `Err` carries the
    /// code the viewer is told.
    fn gate(&self, state: &AppState) -> Result<(), &'static str>;
}

/// A member's account browser: the account the viewer was opened from and
/// the browser key it attached to (its own, or its share's).
struct AccountSubject {
    instance: InstanceRef,
    account: ProviderAccountId,
    key: ProviderAccountId,
}

impl ViewerSubject for AccountSubject {
    fn key(&self) -> &ProviderAccountId {
        &self.key
    }

    fn present(&self, event: &StateEvent) -> serde_json::Value {
        let mut event = event.clone();
        if event.instance.account_id == self.key {
            event.instance.account_id = self.account.clone();
        }
        json!(event)
    }

    fn still_admitted<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        owner: &'a str,
        connection: &'a crate::machine_control::ConnectionToken,
    ) -> futures::future::BoxFuture<'a, Result<(), &'static str>> {
        Box::pin(async move {
            // The member must still be admitted and still use the attached
            // browser: leaving a share, or the share's deletion, ends the
            // viewer.
            match super::admit(state, owner, &self.account).await {
                Ok(now) if now.key != self.key => Err("browser_share_changed"),
                Ok(now) => {
                    super::network::admitted_on(state, &now, connection, &self.instance).await
                }
                Err(code) => Err(code),
            }
        })
    }

    fn gate(&self, state: &AppState) -> Result<(), &'static str> {
        if super::gate_open(state) {
            Ok(())
        } else {
            Err("machine_browser_not_enabled")
        }
    }
}

/// Upgrade an attached viewer: the session keeps the principal's
/// credentials for continuing authorization and relays until either side
/// ends, the subject's admission is withdrawn or the viewer is cancelled.
pub fn serve_upgrade(
    ws: WebSocketUpgrade,
    state: Arc<AppState>,
    (subject, initial): (Box<dyn ViewerSubject>, serde_json::Value),
    attached: AttachedCore,
    (principal, headers, device_identity): (
        ProductPrincipal,
        &HeaderMap,
        Option<crate::client_auth::DeviceAccessIdentity>,
    ),
) -> Response {
    let via_cookie = state.product_auth_enabled
        && crate::product_auth::user_cookie_token(headers).is_some()
        && crate::product_auth::bearer_token(headers).is_none();
    let session = ViewerSession {
        subject,
        instance: attached.instance,
        attachment_id: attached.attachment_id,
        connection: attached.connection,
        principal,
        via_cookie,
        cookie_token: crate::product_auth::user_cookie_token(headers),
        bearer: crate::product_auth::bearer_token(headers),
        device_identity,
        initial,
    };
    let (delivered, cancelled) = (attached.delivered, attached.cancelled);
    ws.protocols([SUBPROTOCOL])
        .on_upgrade(move |socket| serve(socket, state, session, delivered, cancelled))
}

/// A Machine-confirmed attachment, registered as the browser key's viewer.
pub struct AttachedCore {
    /// The browser key attached.
    pub key: ProviderAccountId,
    pub instance: InstanceRef,
    pub attachment_id: String,
    pub connection: crate::machine_control::ConnectionToken,
    pub event: StateEvent,
    delivered: tokio::sync::oneshot::Receiver<WebSocket>,
    cancelled: tokio::sync::watch::Receiver<bool>,
}

/// Who a viewer registration names: the browser key, its owner, the
/// identity the viewer was opened from (a member's card, or another
/// browser's own id) and the browser identity it was admitted for.
pub struct ViewerRegistration<'a> {
    pub key: &'a ProviderAccountId,
    pub owner: &'a str,
    pub member: &'a str,
    pub identity: String,
}

/// Whether the account's display is taken: by the Machine's view of the
/// instance or by a viewer this Controller has registered (even one that is
/// still attaching). Taking it needs an explicit takeover.
fn occupied(observed: &super::coordinator::Observed, registered_viewer: bool) -> bool {
    observed.event.state == BrowserState::Attached || registered_viewer
}

/// The named instance, attachable only while running: another instance or
/// incarnation on that Machine is `browser_instance_changed`, the same one
/// starting or stopped is `browser_not_running`.
fn attach_target(
    named: Result<super::coordinator::Observed, &'static str>,
) -> Result<super::coordinator::Observed, &'static str> {
    let observed = named?;
    if matches!(
        observed.event.state,
        BrowserState::Detached | BrowserState::Attached
    ) {
        Ok(observed)
    } else {
        Err("browser_not_running")
    }
}

/// Admission, the takeover decision, viewer registration and the Machine's
/// attach, serialized per account: a second viewer waits for the first and
/// then sees it, so it can only replace it by an explicit takeover. The
/// viewer is registered before the final admission check, so a disable or
/// revocation that the check does not see yet cancels it afterwards. Only
/// the named instance on the named Machine is ever attached; another
/// browser of the account is never selected in its place. A member of a
/// share attaches to the share's single instance under the usual takeover
/// rule; the viewer stays recorded as that member's.
async fn attach(
    state: &Arc<AppState>,
    owner: &str,
    member: &ProviderAccountId,
    (machine_id, shown): (&str, &InstanceRef),
    viewport: Viewport,
    takeover: bool,
) -> Result<(super::Resolved, AttachedCore), &'static str> {
    let resolved = super::admit(state, owner, member).await?;
    let target = resolved.inbound(shown)?;
    let registration = ViewerRegistration {
        key: &resolved.key,
        owner,
        member: member.as_str(),
        identity: resolved.identity(),
    };
    let viewer_identity = registration.identity.clone();
    let account = resolved.key.clone();
    let expected = target.clone();
    let attached = attach_core(
        state,
        registration,
        (machine_id, &target),
        (viewport, takeover),
        |connection| {
            Box::pin(async move {
                match super::admit(state, owner, member).await {
                    Ok(now) if now.key != account || now.identity() != viewer_identity => {
                        Err("browser_share_changed")
                    }
                    // A share's browser is attached only over a connection
                    // its gate admits (an uninstalled Provider, a Machine
                    // that stopped enforcing IPv4-only): the viewer never
                    // reaches a refused placement.
                    Ok(now) => {
                        super::network::admitted_on(state, &now, &connection, &expected).await
                    }
                    Err(code) => Err(code),
                }
            })
        },
    )
    .await?;
    Ok((resolved, attached))
}

/// The takeover decision, viewer registration, the final admission check
/// (`recheck`, after registration) and the Machine's attach of exactly the
/// named instance (`target`, on the browser key), serialized per key.
pub async fn attach_core<'a>(
    state: &'a Arc<AppState>,
    registration: ViewerRegistration<'_>,
    (machine_id, target): (&str, &InstanceRef),
    (viewport, takeover): (Viewport, bool),
    recheck: impl FnOnce(
        crate::machine_control::ConnectionToken,
    ) -> futures::future::BoxFuture<'a, Result<(), &'static str>>,
) -> Result<AttachedCore, &'static str> {
    let account = registration.key;
    let (owner, member) = (registration.owner, registration.member);
    let target = target.clone();
    let serial = state.browsers.attach_lock(account.as_str());
    let _serial = serial.lock().await;
    let observed = attach_target(super::named_instance(state, account, machine_id, &target))?;
    let machine_id = observed.machine_id.clone();
    if occupied(
        &observed,
        state.browsers.has_viewer(&machine_id, account.as_str()),
    ) && !takeover
    {
        return Err("browser_attached");
    }
    let token = crate::server::random_machine_token().map_err(|_| "unavailable")?;
    let attachment_id = format!(
        "att-{}",
        crate::server::random_machine_token()
            .map(|value| value[..22].to_owned())
            .unwrap_or_else(|_| super::now_ms().to_string())
    );
    let instance = observed.instance();
    let connection = observed.connection.clone();
    let cancelled = state.browsers.register_viewer_with_identity(
        (account.as_str(), owner, member),
        &attachment_id,
        instance.incarnation,
        &connection,
        registration.identity,
    );
    if let Err(code) = recheck(connection.clone()).await {
        state
            .browsers
            .unregister_viewer(&machine_id, account.as_str(), &attachment_id);
        return Err(code);
    }
    let (deliver, delivered) = tokio::sync::oneshot::channel();
    // The Machine opens its half as soon as it attaches, so the token must
    // be known before the command leaves.
    state.browsers.register_pairing(
        token.clone(),
        Pairing {
            created: std::time::Instant::now(),
            connection: connection.clone(),
            deliver,
        },
    );
    let attached = state
        .machine_control
        .browser_command(
            &connection,
            super::request_id("browser-attach"),
            Command::Attach {
                instance: instance.clone(),
                attachment_id: attachment_id.clone(),
                stream_token: token.clone(),
                viewport,
            },
            ATTACH_TIMEOUT,
        )
        .await;
    let refused = match attached {
        Ok(event)
            if event.state == BrowserState::Attached
                && event.instance == instance
                && event.network == observed.event.network
                && event.attachment_id.as_deref() == Some(attachment_id.as_str()) =>
        {
            state
                .browsers
                .confirm_viewer(&machine_id, account.as_str(), &attachment_id);
            return Ok(AttachedCore {
                key: account.clone(),
                instance,
                attachment_id,
                connection,
                event,
                delivered,
                cancelled,
            });
        }
        Ok(event) => {
            tracing::info!(state = ?event.state, reason = ?event.reason, "browser attach refused");
            "browser_attach_refused"
        }
        Err(error) => {
            tracing::warn!(%error, "browser attach failed");
            "browser_attach_failed"
        }
    };
    state.browsers.forget_pairing(&token);
    state
        .browsers
        .unregister_viewer(&machine_id, account.as_str(), &attachment_id);
    Err(refused)
}

struct ViewerSession {
    /// What the viewer shows: the identity it was opened from and the
    /// browser key it attached to.
    subject: Box<dyn ViewerSubject>,
    instance: InstanceRef,
    attachment_id: String,
    connection: crate::machine_control::ConnectionToken,
    principal: ProductPrincipal,
    via_cookie: bool,
    cookie_token: Option<String>,
    bearer: Option<String>,
    device_identity: Option<crate::client_auth::DeviceAccessIdentity>,
    initial: serde_json::Value,
}

async fn serve(
    socket: WebSocket,
    state: Arc<AppState>,
    session: ViewerSession,
    delivered: tokio::sync::oneshot::Receiver<WebSocket>,
    mut cancelled: tokio::sync::watch::Receiver<bool>,
) {
    let (mut viewer_sink, mut viewer_stream) = socket.split();
    let end = relay(
        &state,
        &session,
        &mut viewer_sink,
        &mut viewer_stream,
        delivered,
        &mut cancelled,
    )
    .await;
    tracing::info!(event_name = signal_codes::SignalCode::BrowserViewerEnded.as_str(),
        browser_account = %session.subject.key().as_str(), browser_instance = %session.instance.instance_id,
        browser_attachment = %session.attachment_id, browser_end = end, "browser viewer stream ended");
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        viewer_sink.send(Message::Close(None)),
    )
    .await;
    state.browsers.unregister_viewer(
        session.connection.machine_id(),
        session.subject.key().as_str(),
        &session.attachment_id,
    );
    // Tell the Machine this attachment is gone; a takeover's replacement
    // carries another attachment id and is untouched.
    let _ = state
        .machine_control
        .browser_command(
            &session.connection,
            super::request_id("browser-detach"),
            Command::Detach {
                instance: session.instance.clone(),
                attachment_id: session.attachment_id.clone(),
            },
            std::time::Duration::from_secs(5),
        )
        .await;
}

async fn relay<S, R>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    viewer_sink: &mut S,
    viewer_stream: &mut R,
    delivered: tokio::sync::oneshot::Receiver<WebSocket>,
    cancelled: &mut tokio::sync::watch::Receiver<bool>,
) -> &'static str
where
    S: SinkExt<Message> + Unpin,
    R: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
{
    let machine = tokio::select! {
        delivered = tokio::time::timeout(super::coordinator::Coordinator::pairing_timeout(), delivered) => delivered,
        _ = cancelled.changed() => return "cancelled_before_pairing",
    };
    let machine = match machine {
        Ok(Ok(machine)) => machine,
        Ok(Err(_)) => return "pairing_dropped",
        Err(_) => return "pairing_timeout",
    };
    let (mut machine_sink, mut machine_stream) = machine.split();
    let end = relay_paired(
        state,
        session,
        (viewer_sink, viewer_stream),
        (&mut machine_sink, &mut machine_stream),
        cancelled,
    )
    .await;
    // The Machine's half ends with a close handshake: a socket that is only
    // dropped reads there as a failed connection, which a broken Controller
    // link looks like too. Never awaited: the viewer's own cleanup (its
    // registration, the Machine's detach) does not wait on this socket.
    // Not after an end on the Machine's own half: the Machine closed or
    // failed it already, and a send that timed out may still hold a frame
    // of input the handshake would flush to the display after all.
    if closes_machine_half(end) {
        tokio::spawn(async move {
            let _ = tokio::time::timeout(
                MACHINE_CLOSE_TIMEOUT,
                machine_sink.send(Message::Close(None)),
            )
            .await;
        });
    }
    end
}

/// Whether a relay that ended with `end` owes the Machine's half a close
/// handshake: every end but those of that half itself.
fn closes_machine_half(end: &str) -> bool {
    !end.starts_with("machine_")
}

/// The paired stream: the attachment's first use, then the relay.
async fn relay_paired<S, R, MS, MR>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    (viewer_sink, viewer_stream): (&mut S, &mut R),
    (machine_sink, machine_stream): (&mut MS, &mut MR),
    cancelled: &mut tokio::sync::watch::Receiver<bool>,
) -> &'static str
where
    S: SinkExt<Message> + Unpin,
    R: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
    MS: SinkExt<Message> + Unpin,
    MR: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
{
    // Pairing is the first use of the attachment: everything is checked
    // again, the principal included, before a frame is relayed.
    if !principal_valid(state, session).await {
        let _ = viewer_sink.send(ws_close_auth_required()).await;
        return "auth_required";
    }
    if let Err(end) = still_admitted(state, session, viewer_sink).await {
        return end;
    }
    if send_json(
        viewer_sink,
        &json!({"type":"state","state":session.initial}),
    )
    .await
    .is_err()
    {
        return "viewer_closed";
    }
    let initial_deadline_ms = match session.cookie_token.as_deref() {
        Some(token) => match renew_auth(state, session, viewer_sink, token).await {
            Ok(next_due_at_ms) => next_due_at_ms,
            Err(end) => return end,
        },
        None => i64::MAX,
    };
    relay_frames(
        state,
        session,
        (viewer_sink, viewer_stream),
        (machine_sink, machine_stream),
        cancelled,
        initial_deadline_ms,
    )
    .await
}

/// One select loop owns both hops and every authorization deadline.
async fn relay_frames<S, R, MS, MR>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    (viewer_sink, viewer_stream): (&mut S, &mut R),
    (machine_sink, machine_stream): (&mut MS, &mut MR),
    cancelled: &mut tokio::sync::watch::Receiver<bool>,
    initial_deadline_ms: i64,
) -> &'static str
where
    S: SinkExt<Message> + Unpin,
    R: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
    MS: SinkExt<Message> + Unpin,
    MR: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
{
    let auth_deadline =
        tokio::time::sleep_until(product_auth_deadline_instant(initial_deadline_ms));
    tokio::pin!(auth_deadline);
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    heartbeat.tick().await;
    loop {
        tokio::select! {
            _ = cancelled.changed() => return "replaced",
            message = viewer_stream.next() => {
                match message {
                    Some(Ok(Message::Binary(bytes))) => {
                        if bytes.len() > MAX_FRAME_BYTES {
                            return "viewer_frame_too_large";
                        }
                        // Input never reaches a browser behind a closed gate
                        // or after this viewer was cancelled (identity
                        // changes and deletions cancel it directly).
                        if *cancelled.borrow() {
                            return "replaced";
                        }
                        if let Err(end) = gate_still_open(state, session, viewer_sink).await {
                            return end;
                        }
                        if tokio::time::timeout(FRAME_TIMEOUT, machine_sink.send(Message::Binary(bytes))).await.is_err() {
                            return "machine_stalled";
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Err(end) = viewer_control(state, session, viewer_sink, &text).await {
                            return end;
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => return "viewer_closed",
                    Some(Err(_)) => return "viewer_error",
                }
            }
            message = machine_stream.next() => {
                match message {
                    Some(Ok(Message::Binary(bytes))) => {
                        if bytes.len() > MAX_FRAME_BYTES {
                            return "machine_frame_too_large";
                        }
                        if *cancelled.borrow() {
                            return "replaced";
                        }
                        if let Err(end) = gate_still_open(state, session, viewer_sink).await {
                            return end;
                        }
                        if tokio::time::timeout(FRAME_TIMEOUT, viewer_sink.send(Message::Binary(bytes))).await.is_err() {
                            return "viewer_stalled";
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Text(_))) => return "machine_protocol_error",
                    Some(Ok(Message::Close(_))) | None => return "machine_closed",
                    Some(Err(_)) => return "machine_error",
                }
            }
            () = &mut auth_deadline, if session.via_cookie => {
                let Some(token) = session.cookie_token.as_deref() else {
                    let _ = viewer_sink.send(ws_close_auth_required()).await;
                    return "auth_required";
                };
                match renew_auth(state, session, viewer_sink, token).await {
                    Ok(next_due_at_ms) => {
                        auth_deadline.as_mut().reset(product_auth_deadline_instant(next_due_at_ms));
                    }
                    Err(end) => return end,
                }
            }
            _ = heartbeat.tick() => {
                if !principal_valid(state, session).await {
                    let _ = viewer_sink.send(ws_close_auth_required()).await;
                    return "auth_required";
                }
                if let Err(end) = still_admitted(state, session, viewer_sink).await {
                    return end;
                }
                if tokio::time::timeout(FRAME_TIMEOUT, viewer_sink.send(Message::Ping(Vec::new().into()))).await.is_err() {
                    return "viewer_stalled";
                }
            }
        }
    }
}

/// One text frame from the viewer: a lease renewal or a resize request,
/// accepted only while the principal is still valid. `Err` ends the stream.
async fn viewer_control<S>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    viewer_sink: &mut S,
    text: &str,
) -> Result<(), &'static str>
where
    S: SinkExt<Message> + Unpin,
{
    if !principal_valid(state, session).await {
        let _ = viewer_sink.send(ws_close_auth_required()).await;
        return Err("auth_required");
    }
    let Ok(control) = serde_json::from_str::<ViewerControl>(text) else {
        return Err("viewer_protocol_error");
    };
    // Every renewal and resize re-checks the account's admission, the
    // attachment and the Machine connection, not only the principal.
    still_admitted(state, session, viewer_sink).await?;
    match control {
        ViewerControl::Lease => {
            let expires_at_ms = super::now_ms().saturating_add(LEASE_EXPIRY_MS);
            if state
                .machine_control
                .browser_lease(
                    &session.connection,
                    session.instance.clone(),
                    session.attachment_id.clone(),
                    expires_at_ms,
                )
                .is_err()
            {
                return Err("machine_connection_changed");
            }
        }
        ViewerControl::Resize { width, height } => {
            let result = state
                .machine_control
                .browser_command(
                    &session.connection,
                    super::request_id("browser-resize"),
                    Command::Resize {
                        instance: session.instance.clone(),
                        attachment_id: session.attachment_id.clone(),
                        width,
                        height,
                    },
                    std::time::Duration::from_secs(15),
                )
                .await;
            let reply = match result {
                Ok(event) => json!({"type":"state","state":session.subject.present(&event)}),
                Err(error) => {
                    tracing::info!(%error, "browser resize failed");
                    json!({"type":"error","code":"resize_failed"})
                }
            };
            if send_json(viewer_sink, &reply).await.is_err() {
                return Err("viewer_closed");
            }
        }
    }
    Ok(())
}

async fn principal_valid(state: &Arc<AppState>, session: &ViewerSession) -> bool {
    principal_still_valid(
        state,
        session.via_cookie,
        session.cookie_token.as_deref(),
        session.bearer.as_deref(),
        session.device_identity.as_ref(),
        &session.principal,
    )
    .await
}

/// Ends the stream unless the account is still admitted (Service gate,
/// availability, browser enablement, and a share's Machine gate on the
/// attached connection), this attachment is still the account's viewer and
/// its Machine connection is still current. The viewer is told the refusal
/// code first.
async fn still_admitted<S>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    viewer_sink: &mut S,
) -> Result<(), &'static str>
where
    S: SinkExt<Message> + Unpin,
{
    if !state.machine_control.is_current(&session.connection) {
        return Err("machine_connection_changed");
    }
    if !state.browsers.is_viewer(
        session.connection.machine_id(),
        session.subject.key().as_str(),
        &session.attachment_id,
    ) {
        return Err("replaced");
    }
    let still = session
        .subject
        .still_admitted(state, &session.principal.user_id, &session.connection)
        .await;
    if let Err(code) = still {
        let _ = send_json(viewer_sink, &json!({"type":"error","code":code})).await;
        return Err("admission_withdrawn");
    }
    Ok(())
}

async fn gate_still_open<S>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    viewer_sink: &mut S,
) -> Result<(), &'static str>
where
    S: SinkExt<Message> + Unpin,
{
    let Err(code) = session.subject.gate(state) else {
        return Ok(());
    };
    let _ = send_json(viewer_sink, &json!({"type":"error","code":code})).await;
    Err("admission_withdrawn")
}

/// Replays the product session snapshot to the viewer and closes the stream
/// unless it still belongs to the attached principal; `Ok` carries when the
/// next check is due.
async fn renew_auth<S>(
    state: &Arc<AppState>,
    session: &ViewerSession,
    viewer_sink: &mut S,
    token: &str,
) -> Result<i64, &'static str>
where
    S: SinkExt<Message> + Unpin,
{
    let Some(snapshot) = product_auth_session_message(state, token).await else {
        let _ = viewer_sink.send(ws_close_auth_required()).await;
        return Err("auth_required");
    };
    if send_json(viewer_sink, &snapshot.message).await.is_err() {
        return Err("viewer_closed");
    }
    if !snapshot.valid || snapshot.user_id != session.principal.user_id {
        let _ = viewer_sink.send(ws_close_auth_required()).await;
        return Err("auth_required");
    }
    Ok(snapshot.next_due_at_ms)
}

#[cfg(test)]
mod tests {
    use super::super::coordinator::Observed;
    use super::*;

    #[test]
    fn a_registered_viewer_occupies_the_display_before_the_machine_reports_it() {
        let control = crate::machine_control::MachineControl::default();
        let observed = |state| Observed {
            machine_id: "ovh".into(),
            connection: control.install(
                "ovh".into(),
                "epoch".into(),
                false,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                tokio::sync::mpsc::unbounded_channel().0,
            ),
            event: StateEvent {
                policy_variant: None,
                request_id: None,
                instance: InstanceRef {
                    account_id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
                    instance_id: "b-1".into(),
                    incarnation: 7,
                },
                state,
                reason: None,
                geometry: None,
                scale: None,
                deadline_ms: None,
                attachment_id: None,
                snapshot_generation: None,
                snapshot_at_ms: None,
                profile_revision: Some(1),
                network: None,
                unsaved_state_lost: false,
                observed_at_ms: 1,
            },
            observed_at: std::time::Instant::now(),
        };
        assert!(!occupied(&observed(BrowserState::Detached), false));
        // A first viewer is still attaching: the Machine says detached.
        assert!(occupied(&observed(BrowserState::Detached), true));
        assert!(occupied(&observed(BrowserState::Attached), false));
    }

    #[test]
    fn the_viewer_attaches_only_to_the_running_named_instance() {
        let control = crate::machine_control::MachineControl::default();
        let observed = |state, incarnation| Observed {
            machine_id: "alpha".into(),
            connection: control.install(
                "alpha".into(),
                "epoch".into(),
                false,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                tokio::sync::mpsc::unbounded_channel().0,
            ),
            event: StateEvent {
                policy_variant: None,
                request_id: None,
                instance: InstanceRef {
                    account_id: "11111111-2222-4333-8444-555555555555"
                        .to_owned()
                        .try_into()
                        .unwrap(),
                    instance_id: "b-alpha".into(),
                    incarnation,
                },
                state,
                reason: None,
                geometry: None,
                scale: None,
                deadline_ms: None,
                attachment_id: None,
                snapshot_generation: None,
                snapshot_at_ms: None,
                profile_revision: Some(1),
                network: None,
                unsaved_state_lost: false,
                observed_at_ms: 1,
            },
            observed_at: std::time::Instant::now(),
        };
        let shown = observed(BrowserState::Detached, 7).event.instance;
        let target = |observed: Option<Observed>| {
            attach_target(super::super::exact_instance(observed, &shown))
                .map(|observed| observed.event.instance)
        };
        assert_eq!(
            target(Some(observed(BrowserState::Detached, 7))),
            Ok(shown.clone())
        );
        assert_eq!(
            target(Some(observed(BrowserState::Attached, 7))),
            Ok(shown.clone())
        );
        // The Machine restarted it, or it is starting or stopping: never
        // another browser in its place.
        assert_eq!(
            target(Some(observed(BrowserState::Detached, 8))),
            Err("browser_instance_changed")
        );
        assert_eq!(
            target(Some(observed(BrowserState::Starting, 7))),
            Err("browser_not_running")
        );
        assert_eq!(
            target(Some(observed(BrowserState::Stopping, 7))),
            Err("browser_not_running")
        );
        assert_eq!(target(None), Err("browser_not_running"));
    }

    #[test]
    fn only_an_end_outside_the_machine_s_half_closes_it_with_a_handshake() {
        // The viewer left, was replaced, or lost its admission.
        for end in [
            "viewer_closed",
            "viewer_error",
            "viewer_stalled",
            "viewer_frame_too_large",
            "replaced",
            "auth_required",
            "admission_withdrawn",
        ] {
            assert!(closes_machine_half(end), "{end}");
        }
        // A send to the Machine that timed out may still hold input: the
        // socket is dropped, never flushed by a handshake. A Machine whose
        // connection changed tore its streams down itself.
        for end in [
            "machine_stalled",
            "machine_closed",
            "machine_error",
            "machine_frame_too_large",
            "machine_protocol_error",
            "machine_connection_changed",
        ] {
            assert!(!closes_machine_half(end), "{end}");
        }
    }

    #[tokio::test]
    async fn attachment_admission_is_serialized_per_account() {
        let coordinator = super::super::coordinator::Coordinator::default();
        let lock = coordinator.attach_lock("account");
        let held = lock.lock().await;
        let same = coordinator.attach_lock("account");
        assert!(same.try_lock().is_err());
        let other = coordinator.attach_lock("other");
        assert!(other.try_lock().is_ok());
        drop(held);
        assert!(same.try_lock().is_ok());
    }
}

#[tokio::test]
async fn pinned_attach_and_commands_refuse_restricted_machines() {
    let dir = tempfile::tempdir().unwrap();
    let (state, store) = super::navigate_tests::fixture_state(dir.path()).await;
    let id = super::navigate_tests::add_account(&store, "add", "claude-code", "Test").await;
    let (instance, _) =
        super::tests::two_machine_browsers(&state.machine_control, &state.browsers, &id);
    let viewport = Viewport {
        width: 800,
        height: 600,
        scale: 1,
    };
    assert_eq!(
        attach(&state, "owner", &id, ("alpha", &instance), viewport, false)
            .await
            .err(),
        Some(super::families::RESTRICTED)
    );
    assert_eq!(
        super::instance_command(
            &state,
            "owner",
            (&id, super::Authority::Launch),
            ("alpha", &instance),
            super::IdentityFence::None,
            |instance| Command::Snapshot { instance },
            super::COMMAND_TIMEOUT
        )
        .await
        .err(),
        Some(super::families::RESTRICTED)
    );
}
