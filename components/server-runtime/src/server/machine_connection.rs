//! The authenticated Machine connection: handshake, writer and runtime tunnel
//! tasks, per-frame handling, provider authentication sync and presence.

pub mod serialized_admission;
use super::*;
use crate::config::schema::PROJECTS_PICKER_HIDDEN;
use crate::machine_control::{ConnectionToken, GatewayInstall};
use crate::machine_protocol::execution;
use crate::managed_calls::protocol::Grant;
use std::collections::VecDeque;
use tokio::net::UnixStream;
use tokio::time::{Duration, Instant};

use crate::remote_runtime::pump_observation::{
    DeliveryReceiver, DeliverySender, PumpObservation, delivery_queue, frame_phase,
};
mod frames;
mod liveness;
mod picker_hidden;
mod snapshots;
use frames::*;
pub use liveness::MachineLivenessHandle;

#[derive(Clone)]
pub struct MachineSnapshots {
    pub store: Option<Store>,
    pub hub: Hub,
    pub runtime_router: Arc<RuntimeRouter>,
    pub machine_control: Arc<MachineControl>,
    pub desired_components: Arc<crate::machine_convergence::DesiredComponentSource>,
    pub component_convergence: Arc<crate::machine_convergence::ConvergenceState>,
    pub convergence_freeze: Arc<crate::machine_convergence::ConvergenceFreeze>,
    pub desired_plugins: Arc<crate::machine_convergence::PluginDesiredSource>,
    pub product_auth_enabled: bool,
    pub revision: Arc<AtomicU64>,
    pub service_config: crate::config::Handle,
}

pub fn project_machine_health(
    status: &str,
    runtime_connected: bool,
    control_connection_age: Option<std::time::Duration>,
    automatic_update_pending: bool,
    observed_at_ms: i64,
    last_seen_at_ms: Option<i64>,
) -> crate::machine_protocol::MachineHealth {
    use crate::machine_protocol::{MachineHealth, MachineHealthReason, MachineHealthState};

    let (state, reason) = match status {
        "online" if runtime_connected => (
            MachineHealthState::Ready,
            MachineHealthReason::RuntimeConnected,
        ),
        "online"
            if automatic_update_pending
                && control_connection_age
                    .is_some_and(|age| age < MACHINE_COMPONENT_RECONCILIATION_GRACE) =>
        {
            (
                MachineHealthState::Updating,
                MachineHealthReason::MachineUpdating,
            )
        }
        "online"
            if control_connection_age.is_some_and(|age| age < MACHINE_RUNTIME_STARTUP_GRACE) =>
        {
            (
                MachineHealthState::Starting,
                MachineHealthReason::RuntimeStarting,
            )
        }
        "online" if control_connection_age.is_some() => (
            MachineHealthState::Degraded,
            MachineHealthReason::RuntimeUnavailable,
        ),
        "online" => (
            MachineHealthState::Degraded,
            MachineHealthReason::TransportUnavailable,
        ),
        "reconnecting" => (
            MachineHealthState::Reconnecting,
            MachineHealthReason::TransportReconnecting,
        ),
        "updating" => (
            MachineHealthState::Updating,
            MachineHealthReason::MachineUpdating,
        ),
        "degraded" => (
            MachineHealthState::Degraded,
            MachineHealthReason::MachineReportedDegraded,
        ),
        "offline" => (
            MachineHealthState::Offline,
            MachineHealthReason::MachineOffline,
        ),
        _ => (
            MachineHealthState::Degraded,
            MachineHealthReason::UnknownMachineStatus,
        ),
    };
    MachineHealth {
        state,
        reason,
        observed_at_ms,
        last_seen_at_ms,
    }
}

/// Keep browser Machine snapshots current with reconnect grace and Service
/// picker policy for as long as the durable registry is available.
pub fn spawn_machine_presence_sweeper(
    store: Option<&Store>,
    machine_snapshots: &MachineSnapshots,
    shutdown: &watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let store = store?.clone();
    let snapshots = machine_snapshots.clone();
    let mut shutdown = shutdown.clone();
    let mut config_changes = snapshots.service_config.subscribe_live_changes();
    let mut picker_hidden = snapshots.service_config.get(&PROJECTS_PICKER_HIDDEN);
    Some(tokio::spawn(async move {
        let mut sweep = tokio::time::interval(MACHINE_RECONNECT_SWEEP_INTERVAL);
        sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let presence_changed = tokio::select! {
                _ = sweep.tick() => match store.expire_machine_reconnects().await {
                    Ok(expired) => {
                        if expired > 0 {
                            tracing::warn!(expired, "Machine reconnect grace expired");
                        }
                        expired > 0
                    }
                    Err(error) => {
                        tracing::warn!(%error, "expiring Machine reconnect grace");
                        false
                    }
                },
                Ok(()) = config_changes.changed() => false,
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
            };
            if (presence_changed
                || snapshots.service_config.get(&PROJECTS_PICKER_HIDDEN) != picker_hidden)
                && let Some(published) = snapshots.try_publish().await
            {
                picker_hidden = published;
            }
        }
    }))
}

pub fn is_transient_machine_disconnect(error: &str) -> bool {
    error.contains("is not connected") || error.contains("disconnected")
}

pub async fn await_machine_command(
    state: &AppState,
    machine_id: &str,
    request_id: String,
    command: crate::machine_protocol::MachineCommand,
    operation: &'static str,
    timeout: std::time::Duration,
) -> Response {
    let started = std::time::Instant::now();
    let result = state
        .machine_control
        .command_request_with_timeout(machine_id, request_id.clone(), command, timeout)
        .await;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match result {
        Ok(()) => {
            tracing::info!(
                %machine_id,
                %request_id,
                operation,
                elapsed_ms,
                "Machine command completed"
            );
            Json(MachineCommandResponse { request_id }).into_response()
        }
        Err(error) => {
            tracing::warn!(
                %machine_id,
                %request_id,
                operation,
                elapsed_ms,
                timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                %error,
                "Machine command failed"
            );
            (machine_command_error_status(&error), error).into_response()
        }
    }
}

pub async fn reconcile_machine_account_grants(
    state: &Arc<AppState>,
    machine_id: &str,
) -> Result<(), String> {
    let store = state
        .store
        .as_ref()
        .ok_or("Provider authentication requires persistence")?;
    let key = store
        .machine_encryption_public_key(machine_id)
        .await
        .map_err(|error| error.to_string())?
        .ok_or("Machine has no enrolled encryption key")?;
    let statuses = state
        .provider_auth
        .machine_account_replica_statuses(&key)
        .map_err(|error| error.to_string())?;
    for status in statuses {
        if let Err(error) =
            sync_and_mark_account_grant(state, machine_id, &status.provider_id, &status.account_id)
                .await
        {
            tracing::warn!(%error, %machine_id, account = status.account_id.as_str(), provider = %status.provider_id,
                "account credential reconciliation remains pending");
        }
    }
    provider_accounts::portable::reconcile_machine(&state.accounts, machine_id).await;
    Ok(())
}

/// The signed method a candidate names must accept its native evidence.
fn candidate_evidence(
    package: &cowboy_provider_sdk::ProviderPackage,
    auth_method: &str,
    provider_id: &str,
    account_id: &crate::provider_account::ProviderAccountId,
    native_identity: Option<&crate::provider_account::NativeIdentity>,
) -> Result<(), String> {
    let method = package
        .manifest
        .authentication
        .methods
        .iter()
        .find(|method| method.id == auth_method)
        .ok_or_else(|| "authentication method is not declared".to_owned())?;
    provider_accounts::validate_native_evidence(
        provider_id,
        account_id,
        method.native_identity.as_ref(),
        native_identity,
    )
    .map_err(str::to_owned)
}

#[allow(clippy::too_many_arguments)]
pub async fn accept_service_auth_candidate(
    state: &Arc<AppState>,
    machine_id: &str,
    request_id: &str,
    provider_id: &str,
    account_id: &crate::provider_account::ProviderAccountId,
    native_identity: Option<&crate::provider_account::NativeIdentity>,
    auth_method: &str,
    provider_version: &str,
    generation_digest: &str,
    auth_contract_fingerprint: &str,
    portable_schema: &str,
    values: BTreeMap<String, String>,
    account_label: Option<String>,
) -> Result<(), String> {
    if !account_id.is_default() {
        return provider_accounts::login::accept(
            &state.accounts,
            provider_accounts::login::Candidate {
                machine: machine_id,
                request: request_id,
                provider: provider_id,
                account: account_id,
                identity: native_identity,
                version: provider_version,
                digest: generation_digest,
                contract: auth_contract_fingerprint,
                bundle: crate::machine_protocol::PortableCredentialBundle {
                    portable_schema: portable_schema.into(),
                    method_id: auth_method.into(),
                    values,
                },
            },
        )
        .await;
    }
    let (executor, statuses) = {
        let mut executors = state.provider_auth_executors.lock();
        let executor = executors
            .get_mut(request_id)
            .ok_or_else(|| "authentication executor is no longer active".to_owned())?;
        if !executor.active(&state.machine_control, now_ms()) {
            return Err("authentication executor expired or disconnected".to_owned());
        }
        if !executor.accepts_candidate(
            machine_id,
            account_id,
            provider_id,
            auth_method,
            provider_version,
            generation_digest,
            auth_contract_fingerprint,
        ) {
            return Err("authentication candidate does not match its executor".to_owned());
        }
        if executor.promotion_started {
            return Ok(());
        }
        let package = state
            .provider_catalog
            .package(provider_id, provider_version, generation_digest)
            .ok_or_else(|| {
                "authentication candidate references an untrusted Agent Plugin release".to_owned()
            })?;
        if package.manifest.compatibility.auth_contract_fingerprint != auth_contract_fingerprint {
            return Err("authentication candidate contract fingerprint mismatch".to_owned());
        }
        if package.manifest.authentication.portable_schema != portable_schema {
            return Err("authentication candidate portable schema mismatch".to_owned());
        }
        candidate_evidence(
            &package,
            auth_method,
            provider_id,
            account_id,
            native_identity,
        )?;
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: portable_schema.to_owned(),
            method_id: auth_method.to_owned(),
            values,
        };
        let packages = state
            .provider_catalog
            .packages_for_authentication_scope(portable_schema);
        let statuses = executor.promote_once(|expected_generation| {
            (if packages.len() == 1 {
                state
                    .provider_auth
                    .commit(
                        &packages[0],
                        &bundle,
                        account_label.clone(),
                        Some(expected_generation),
                    )
                    .map(|status| vec![status])
            } else {
                state.provider_auth.commit_shared(
                    &packages,
                    &bundle,
                    account_label.clone(),
                    provider_id,
                    Some(expected_generation),
                )
            })
            .map_err(|error| error.to_string())
        })?;
        let Some(statuses) = statuses else {
            return Ok(());
        };
        (executor.clone(), statuses)
    };
    let (statuses, replicas) = distribute_and_mark_provider_auth(state, statuses).await;
    recover_failed_provider_sessions(state, &statuses, &replicas).await;
    usage_credentials_changed(state, &statuses);
    let mut warnings = Vec::new();
    if !statuses
        .iter()
        .any(|status| status.provider_id == provider_id)
    {
        warnings.push("shared Provider authentication status is incomplete".to_owned());
    }
    state.machine_control.record_service_login(
        machine_id,
        crate::machine_control::ServiceLoginNotice {
            request_id: request_id.to_owned(),
            provider: provider_id.to_owned(),
            state: crate::machine_protocol::AuthState::SignedIn,
            account_label: account_label.clone(),
            detail: Some(if warnings.is_empty() {
                "authentication is owned and synchronized by Matrix Service".to_owned()
            } else {
                format!(
                    "authentication is owned by Matrix Service; {}",
                    warnings.join("; ")
                )
            }),
        },
    );

    // Promotion and Machine distribution are the security boundary. Report
    // success before cleaning the disposable executor home so a slow cleanup
    // cannot leave the UI looking as though credential ownership is unresolved.
    let finalize_request_id = machine_request_id("provider-auth-finalize");
    if let Err(error) = state
        .machine_control
        .command_on_connection(
            &executor.connection,
            finalize_request_id.clone(),
            crate::machine_protocol::MachineCommand::FinalizeProviderAuthCandidate {
                request_id: finalize_request_id,
                account_id: executor.account_id.clone(),
                provider_id: provider_id.to_owned(),
                auth_method: auth_method.to_owned(),
                candidate_request_id: request_id.to_owned(),
            },
        )
        .await
        .map_err(|error| error.detail)
    {
        tracing::warn!(%error, %provider_id, %request_id, "cleaning temporary Provider authentication home");
        state.machine_control.record_service_login(
            machine_id,
            crate::machine_control::ServiceLoginNotice {
                request_id: request_id.to_owned(),
                provider: provider_id.to_owned(),
                state: crate::machine_protocol::AuthState::SignedIn,
                account_label,
                detail: Some(format!(
                    "authentication is owned by Matrix Service; temporary executor cleanup is pending: {error}"
                )),
            },
        );
    }
    Ok(())
}

pub async fn write_machine_messages<S>(
    sink: S,
    messages: mpsc::UnboundedReceiver<Message>,
    features: impl Into<crate::machine_transport::Features>,
    credit: Option<Arc<crate::machine_transport::Credit>>,
) -> anyhow::Result<()>
where
    S: SinkExt<Message> + Unpin,
{
    crate::machine_transport::write(sink, messages, features, credit).await
}

pub async fn write_machine_messages_with_hints<S>(
    sink: S,
    messages: mpsc::UnboundedReceiver<Message>,
    hints: mpsc::Receiver<String>,
    features: impl Into<crate::machine_transport::Features>,
    credit: Option<Arc<crate::machine_transport::Credit>>,
) -> anyhow::Result<()>
where
    S: SinkExt<Message> + Unpin,
{
    crate::machine_transport::write_with_hints(sink, messages, Some(hints), features, credit).await
}

pub async fn write_machine_messages_with_hints_until_retired<S>(
    sink: S,
    messages: mpsc::UnboundedReceiver<Message>,
    hints: mpsc::Receiver<String>,
    features: impl Into<crate::machine_transport::Features>,
    credit: Option<Arc<crate::machine_transport::Credit>>,
    retired: Arc<crate::machine_transport::RetirementFence>,
) -> anyhow::Result<()>
where
    S: SinkExt<Message> + Unpin,
{
    crate::machine_transport::write_with_hints_until_retired(
        sink,
        messages,
        Some(hints),
        features,
        credit,
        retired,
    )
    .await
}

#[allow(clippy::result_unit_err)]
pub fn queue_machine_message(
    tx: &mpsc::UnboundedSender<Message>,
    message: Message,
) -> Result<(), ()> {
    tx.send(message).map_err(|_| ())
}

#[allow(clippy::result_unit_err)]
pub fn queue_machine_json<T: Serialize>(
    tx: &mpsc::UnboundedSender<Message>,
    message: &T,
) -> Result<(), ()> {
    let text = serde_json::to_string(message).map_err(|_| ())?;
    queue_machine_message(tx, Message::Text(text.into()))
}

pub async fn forward_machine_runtime_frames<R>(
    mut reader: crate::runtime_wire::FrameReader<R>,
    tx: mpsc::Sender<crate::runtime_wire::Frame>,
) -> anyhow::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
{
    loop {
        let frame = reader
            .next()
            .await
            .context("reading Controller runtime frame")?
            .ok_or_else(|| anyhow::anyhow!("Controller runtime tunnel closed"))?;
        tx.send(frame)
            .await
            .map_err(|_| anyhow::anyhow!("Machine WebSocket runtime bridge closed"))?;
    }
}

struct RuntimePacket {
    kind: &'static str,
    wire: Vec<u8>,
}

impl RuntimePacket {
    async fn encode(frame: crate::runtime_wire::Frame) -> anyhow::Result<Self> {
        let kind = frame_phase(&frame);
        let mut wire = Vec::new();
        crate::runtime_wire::write_frame(&mut wire, &frame).await?;
        Ok(Self { kind, wire })
    }
}

type PendingDelivery<'a> = futures::future::BoxFuture<'a, anyhow::Result<()>>;

async fn queue_runtime_packet(
    tx: &DeliverySender<RuntimePacket>,
    frame: crate::runtime_wire::Frame,
) -> anyhow::Result<()> {
    let packet = RuntimePacket::encode(frame).await?;
    let bytes = packet.wire.len() - 4;
    tx.send(packet, bytes).await
}

async fn runtime_writer_loop<W: tokio::io::AsyncWrite + Unpin>(
    mut writer: W,
    mut rx: DeliveryReceiver<RuntimePacket>,
    pump: PumpObservation,
    machine: String,
) -> anyhow::Result<()> {
    while let Some(packet) = rx.recv().await {
        pump.write_packet(&mut writer, &packet.wire, packet.kind, &rx.gauge, &machine)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
pub async fn write_machine_runtime_frames<W: tokio::io::AsyncWrite + Unpin>(
    mut writer: W,
    mut rx: mpsc::UnboundedReceiver<crate::runtime_wire::Frame>,
) -> anyhow::Result<()> {
    let pump = PumpObservation::default();
    let gauge = crate::remote_runtime::pump_observation::QueueGauge::default();
    while let Some(frame) = rx.recv().await {
        let packet = RuntimePacket::encode(frame).await?;
        pump.write_packet(&mut writer, &packet.wire, packet.kind, &gauge, "test")
            .await?;
    }
    Ok(())
}

fn report_runtime_writer_failure(machine: &str, runtime: &RemoteRuntime, error: &anyhow::Error) {
    let pump = runtime.pump_progress();
    tracing::warn!(
        %error, machine,
        reader_phase = pump.phase, reader_phase_ms = pump.duration_ms,
        reader_recent_slow = ?pump.recent_slow,
        reader_worker_stage = ?pump.worker_stage,
        reader_recent_worker_stage = ?pump.recent_worker_stage,
        "Machine runtime writer stopped"
    );
}

fn queue_outbound_machine_command(
    machine_control: &MachineControl,
    connection: &crate::machine_control::ConnectionToken,
    machine_write_tx: &mpsc::UnboundedSender<Message>,
    machine_id: &str,
    command: crate::machine_protocol::MachineCommand,
) -> Result<(), ()> {
    if !machine_control.is_current(connection) {
        tracing::info!(
            machine = %machine_id,
            "dropping queued control command for retired Machine connection"
        );
        return Err(());
    }
    queue_machine_json(
        machine_write_tx,
        &crate::machine_protocol::MachineFrame::Command { command },
    )
}

fn queue_outbound_runtime_frame(
    machine_control: &MachineControl,
    connection: &crate::machine_control::ConnectionToken,
    machine_write_tx: &mpsc::UnboundedSender<Message>,
    machine_id: &str,
    frame: crate::runtime_wire::Frame,
) -> Result<(), ()> {
    if !machine_control.is_current(connection) {
        tracing::info!(
            machine = %machine_id,
            "dropping outbound runtime frame for retired Machine connection"
        );
        return Err(());
    }
    if matches!(
        frame,
        crate::runtime_wire::Frame::PostEditInspectRequest { .. }
            | crate::runtime_wire::Frame::PostEditInspectReply { .. }
    ) {
        tracing::warn!(
            machine = %machine_id,
            "dropping local-only post-edit diagnostic frame on Controller primary WebSocket egress"
        );
        return Ok(());
    }
    queue_machine_json(
        machine_write_tx,
        &crate::machine_protocol::MachineFrame::Runtime { frame },
    )
    .map_err(|_| ())
}

enum MachineIoEvent {
    Command(Option<Box<crate::machine_protocol::MachineCommand>>),
    RuntimeFrame(Option<Box<crate::runtime_wire::Frame>>),
    Socket(Option<Result<Message, axum::Error>>),
}

async fn next_machine_io_event<S>(
    machine_command_rx: &mut mpsc::UnboundedReceiver<crate::machine_protocol::MachineCommand>,
    runtime_frame_rx: &mut mpsc::Receiver<crate::runtime_wire::Frame>,
    socket_stream: &mut S,
    pending: &mut VecDeque<PendingDelivery<'_>>,
) -> MachineIoEvent
where
    S: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
{
    tokio::select! {
        command = machine_command_rx.recv() => MachineIoEvent::Command(command.map(Box::new)),
        frame = runtime_frame_rx.recv() => MachineIoEvent::RuntimeFrame(frame.map(Box::new)),
        message = std::future::poll_fn(|cx| {
            // Poll only the oldest admission. One lookahead lets a ping,
            // heartbeat or gateway request pass a blocked runtime enqueue.
            // A second reliable frame applies transport backpressure.
            while let Some(send) = pending.front_mut() {
                match send.as_mut().poll(cx) {
                    std::task::Poll::Ready(Ok(())) => { pending.pop_front(); }
                    std::task::Poll::Ready(Err(error)) => {
                        tracing::warn!(%error, "Machine runtime enqueue failed");
                        return std::task::Poll::Ready(None);
                    }
                    std::task::Poll::Pending if pending.len() == 2 => return std::task::Poll::Pending,
                    std::task::Poll::Pending => break,
                }
            }
            socket_stream.poll_next_unpin(cx)
        }) => MachineIoEvent::Socket(message),
    }
}

pub struct MachineUpgradeCaps {
    pub(super) post_edit_token: Option<String>,
    pub(super) post_edit_workspace: bool,
    pub(super) hibernation_epoch: bool,
    pub(super) managed_resume: bool,
    pub(super) local_mcp: bool,
}

pub async fn handle_machine_ws(
    mut socket: WebSocket,
    state: Arc<AppState>,
    (chunked, compressed, paced, stream): (bool, bool, bool, bool),
    lane_token: Option<String>,
    caps: MachineUpgradeCaps,
) {
    let (post_edit_token, post_edit_workspace) = (caps.post_edit_token, caps.post_edit_workspace);
    let Some(handshake) = machine_handshake(&mut socket, &state).await else {
        return;
    };
    tracing::info!(machine = %handshake.hello.machine_id, chunked, compressed, paced, stream, "Machine connected");
    // Keep WebSocket writes out of the Machine read loop. A runtime replay or
    // command response may fill the socket while the Machine is still sending
    // heartbeats; the read side must continue to make progress independently.
    // Finite runtime replays can exceed a small frame-count bound, so let the
    // per-frame writer timeout fence a genuinely stalled connection instead of
    // disconnecting a healthy Machine merely because the queue briefly bursts.
    let (socket_sink, mut socket_stream) = socket.split();
    let (machine_write_tx, machine_write_rx) = mpsc::unbounded_channel();
    let (hint_ws_tx, hint_ws_rx) = mpsc::channel::<String>(32);
    let execution_calls = Arc::new(tokio::sync::Semaphore::new(64));
    let credit = Arc::new(crate::machine_transport::Credit::default());
    let (machine_command_tx, mut machine_command_rx) = mpsc::unbounded_channel();
    let colocated = machine_colocation(&state, &handshake);
    let (runtime_core, runtime_tunnel) = match UnixStream::pair() {
        Ok(pair) => pair,
        Err(error) => {
            tracing::error!(%error, machine = %handshake.hello.machine_id, "creating Machine runtime tunnel");
            return;
        }
    };
    let (runtime_reader, runtime_writer) = runtime_tunnel.into_split();
    let runtime_reader = crate::runtime_wire::FrameReader::new(runtime_reader);
    let (runtime_frame_tx, mut runtime_frame_rx) = mpsc::channel(MACHINE_RUNTIME_OUTBOUND_CAPACITY);
    let mut runtime_forwarder = tokio::spawn(forward_machine_runtime_frames(
        runtime_reader,
        runtime_frame_tx,
    ));
    let Some((connection, connected_runtime)) = register_current_machine_connection(
        &state,
        &handshake,
        colocated,
        (caps.hibernation_epoch, caps.managed_resume),
        machine_command_tx,
        runtime_core,
        hint_ws_tx,
    )
    .await
    else {
        runtime_forwarder.abort();
        return;
    };
    if caps.local_mcp {
        state.machine_control.mark_local_mcp_supported(&connection);
    }
    let mut egress = frames::new_egress_bridge(&state, &connection, &handshake);
    let (runtime_write_tx, runtime_write_rx) = delivery_queue();
    let mut runtime_writer = tokio::spawn(runtime_writer_loop(
        runtime_writer,
        runtime_write_rx,
        connected_runtime.delivery_observer(),
        handshake.hello.machine_id.clone(),
    ));
    let MachineHandshake {
        store,
        hello,
        challenge_id,
        plugins_reported,
        ..
    } = handshake;
    let mut socket_writer = tokio::spawn(write_machine_messages_with_hints_until_retired(
        socket_sink,
        machine_write_rx,
        hint_ws_rx,
        (chunked, compressed, paced, stream),
        Some(Arc::clone(&credit)),
        connection.retirement_fence(),
    ));
    let (liveness, mut liveness_fenced, liveness_tasks) = liveness::spawn(
        Arc::clone(&state),
        store.clone(),
        &hello.machine_id,
        &challenge_id,
        connection.clone(),
        Arc::clone(&connected_runtime),
        socket_writer.abort_handle(),
    );
    let lanes = Arc::new(crate::machine_lanes::LaneSet::default());
    // Dropped when this connection ends, which refuses further lanes.
    let _lane_registration = lane_token.map(|token| {
        machine_lanes::register(
            token,
            machine_lanes::LaneTarget {
                protocol: handshake.protocol,
                connection: connection.clone(),
                machine_id: hello.machine_id.clone(),
                execution_calls: Arc::clone(&execution_calls),
                primary: machine_write_tx.clone(),
                lanes: Arc::clone(&lanes),
                features: (chunked, compressed, paced, stream),
            },
        )
    });
    let _post_edit_registration = post_edit_token.map(|token| {
        machine_post_edit::register_connection(
            token,
            connection.clone(),
            hello.machine_id.clone(),
            post_edit_workspace,
        )
    });
    state.machine_control.record_remote(
        &connection,
        crate::machine_protocol::MachineEvent::Inventory {
            components: hello.components.clone(),
            workspaces: Some(hello.workspaces.clone()),
            workspace_identities: Some(hello.workspace_identities.clone()),
            workspace_revision: hello.workspace_revision.clone(),
            workspace_owner: hello.workspace_owner,
            observed_at_ms: now_ms(),
        },
    );
    state.machine_snapshots.publish().await;
    if plugins_reported {
        state.machine_control.record_remote(
            &connection,
            crate::machine_protocol::MachineEvent::PluginInventory {
                plugins: hello.plugins.clone(),
                observed_at_ms: now_ms(),
            },
        );
    }
    spawn_machine_reconnect_sync(&state, &hello, &connection);
    let mut inventory = MachineInventory::from_hello(&hello, plugins_reported);
    let (usage_tx, usage_task) = spawn_usage_worker(
        Arc::clone(&state),
        store.clone(),
        hello.machine_id.clone(),
        challenge_id.clone(),
        connection.clone(),
        liveness.clone(),
    );
    let mut link = MachineLink {
        pending: VecDeque::with_capacity(2),
        state: &state,
        hello: &hello,
        liveness: &liveness,
        usage_tx: &usage_tx,
        connection: &connection,
        machine_write_tx: &machine_write_tx,
        execution_calls: &execution_calls,
        lanes: &lanes,
        runtime_write_tx: &runtime_write_tx,
    };
    let mut heartbeat_check = tokio::time::interval(std::time::Duration::from_secs(2));
    heartbeat_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat_check.tick().await;
    let mut heartbeat_watchdog = MachineHeartbeatWatchdog::default();
    let mut decoder = crate::machine_transport::Decoder::new((chunked, compressed, paced, stream));
    // Why the socket ended, and how long it had been silent: a peer close, a
    // transport error or EOF after a stall look alike otherwise.
    let connected_at = std::time::Instant::now();
    let mut last_inbound = connected_at;
    let socket_ended = |cause: &str, error: Option<String>, silent: std::time::Duration| {
        tracing::warn!(
            machine = %hello.machine_id,
            cause,
            error = error.as_deref().unwrap_or(""),
            connected_ms = connected_at.elapsed().as_millis(),
            inbound_idle_ms = silent.as_millis(),
            "Machine WebSocket ended"
        );
    };
    loop {
        let message = tokio::select! {
            biased;
            nonce = egress.next_ping() => {
                if queue_machine_message(&machine_write_tx, Message::Ping(nonce.into())).is_err() { break; }
                continue;
            }
            fenced = &mut liveness_fenced => {
                if fenced.is_ok() {
                    tracing::info!(machine = %hello.machine_id, "Machine connection fenced");
                }
                break;
            }
            written = &mut socket_writer => {
                match written {
                    Ok(Ok(())) => {
                        tracing::warn!(machine = %hello.machine_id, "Machine WebSocket writer stopped");
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(%error, machine = %hello.machine_id, "Machine WebSocket writer failed");
                    }
                    Err(error) => {
                        tracing::warn!(%error, machine = %hello.machine_id, "Machine WebSocket writer task failed");
                    }
                }
                break;
            }
            forwarded = &mut runtime_forwarder => {
                match forwarded {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, machine = %hello.machine_id, "Machine runtime forwarding stopped");
                    }
                    Err(error) => {
                        tracing::warn!(%error, machine = %hello.machine_id, "Machine runtime forwarding task failed");
                    }
                }
                break;
            }
            written = &mut runtime_writer => {
                match written {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        report_runtime_writer_failure(&hello.machine_id, &connected_runtime, &error);
                    }
                    Err(error) => {
                        tracing::warn!(%error, machine = %hello.machine_id, "Machine runtime writer task failed");
                    }
                }
                break;
            }
            _ = heartbeat_check.tick() => {
                if !heartbeat_watchdog.expired_at(std::time::Instant::now()) {
                    continue;
                }
                tracing::warn!(machine = %hello.machine_id, timeout_ms = MACHINE_HEARTBEAT_TIMEOUT.as_millis(), "Machine heartbeat timed out");
                break;
            }
            event = next_machine_io_event(&mut machine_command_rx, &mut runtime_frame_rx, &mut socket_stream, &mut link.pending) => {
                match event {
                    MachineIoEvent::Command(Some(command)) => {
                        if queue_outbound_machine_command(&state.machine_control, &connection, &machine_write_tx, &hello.machine_id, *command).is_err() {
                            break;
                        }
                        continue;
                    }
                    MachineIoEvent::RuntimeFrame(Some(frame)) => {
                        if queue_outbound_runtime_frame(&state.machine_control, &connection, &machine_write_tx, &hello.machine_id, *frame).is_err() {
                            break;
                        }
                        continue;
                    }
                    MachineIoEvent::Command(None) | MachineIoEvent::RuntimeFrame(None) => break,
                    MachineIoEvent::Socket(message) => Some(message),
                }
            }
        };
        let Some(message) = message else {
            continue;
        };
        let silent = last_inbound.elapsed();
        last_inbound = std::time::Instant::now();
        let Some(message) = message else {
            socket_ended("eof", None, silent);
            break;
        };
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                socket_ended("read_error", Some(error.to_string()), silent);
                break;
            }
        };
        let message = match message {
            Message::Binary(bytes) => {
                let decoded = decoder.chunk((chunked, compressed), &bytes).await;
                if let Some(credit) = decoder.credit()
                    && queue_machine_message(&machine_write_tx, credit).is_err()
                {
                    break;
                }
                match decoded {
                    Ok(Some(text)) => Message::Text(text.into()),
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
            Message::Text(text) => {
                if decoder.text(&text).is_err() {
                    break;
                }
                Message::Text(text)
            }
            other => other,
        };
        let Message::Text(text) = message else {
            match message {
                Message::Ping(value) => {
                    if queue_machine_message(&machine_write_tx, Message::Pong(value)).is_err() {
                        break;
                    }
                }
                Message::Close(_) => {
                    socket_ended("close", None, silent);
                    break;
                }
                Message::Pong(payload) => {
                    credit.observe(&payload);
                }
                _ => {}
            }
            continue;
        };
        if egress.consume(&text, now_ms()) {
            connection.finish_initial_witness();
            continue;
        }
        let Ok(frame) =
            crate::machine_protocol::account_scope::legacy_frame(&text, handshake.protocol)
        else {
            break;
        };
        if !state.machine_control.is_current(&connection) {
            break;
        }
        if link
            .handle_frame(&mut inventory, &mut heartbeat_watchdog, frame)
            .is_break()
        {
            break;
        }
    }
    drop(egress);
    liveness_tasks.abort();
    usage_task.abort();
    socket_writer.abort();
    runtime_forwarder.abort();
    runtime_writer.abort();
    state
        .runtime_router
        .remove_if_current(&hello.machine_id, &connected_runtime);
    release_connection(&state, &connection);
    if let Err(error) = store
        .machine_disconnected(
            &hello.machine_id,
            &challenge_id,
            MACHINE_RECONNECT_GRACE_SECONDS,
        )
        .await
    {
        tracing::warn!(%error, machine = %hello.machine_id, "marking Machine offline");
    }
    state.machine_snapshots.publish().await;
}

/// Retire an ended connection; the browser observations it reported die
/// with it.
fn release_connection(state: &AppState, connection: &crate::machine_control::ConnectionToken) {
    state.machine_control.remove_if_current(connection);
    state.accounts.browsers.disconnected(connection);
}

/// Records what the connecting Machine offers: its session capacity for
/// maintenance and its browser capability for owner-operated browsers. The
/// browser view restarts with this connection: a reconnected Machine may
/// have rebooted, and it announces the browsers that survived.
fn observe_hello_capabilities(
    state: &AppState,
    hello: &crate::machine_protocol::MachineHello,
    connection: &crate::machine_control::ConnectionToken,
) {
    state
        .session_maintenance
        .observe_capacity(&hello.machine_id, hello.capacity.clone());
    state
        .accounts
        .browsers
        .connected(connection, hello.browser.clone());
    state
        .machine_control
        .set_background_commands_capability(connection, hello.background_commands.clone());
}

/// Converges a reconnected Machine's account grants, interrupted plugin
/// staging and Provider authentication replicas off the connection loop.
fn spawn_machine_reconnect_sync(
    state: &Arc<AppState>,
    hello: &crate::machine_protocol::MachineHello,
    connection: &crate::machine_control::ConnectionToken,
) {
    // Re-learn the browsers this Machine still holds; nothing from an
    // earlier connection is trusted.
    tokio::spawn(provider_accounts::browser::refresh_placements(
        Arc::clone(&state.accounts),
        connection.clone(),
    ));
    background_commands::reconcile::on_machine_connected(state, hello.machine_id.clone());
    state.automations.on_machine_connected(&hello.machine_id);
    super::colocated_preparation::recover(state, Some(hello.machine_id.clone()));
    let sync_state = Arc::clone(state);
    let machine_id = hello.machine_id.clone();
    tokio::spawn(async move {
        if let Err(error) = reconcile_machine_account_grants(&sync_state, &machine_id).await {
            tracing::warn!(%error, %machine_id, "cannot reconcile account credential grants");
        }
    });
    // A Machine that restarted mid-install proves an interrupted staging
    // attempt durably at startup; release its Service fence without an Operator.
    tokio::spawn(plugin_install::recover_interrupted_staging(
        Arc::clone(&state.plugins),
        hello.machine_id.clone(),
        connection.clone(),
    ));
    // Only this recipient: the reconciler delivers whatever it has not
    // acknowledged, with session recovery on success; no fleet broadcast.
    provider_auth_flow::reconciler::nudge(Some(&hello.machine_id));
}

/// Verify that `challenge_id` is still the durable current connection epoch for
/// this Machine and atomically install both `machine_control` and
/// `runtime_router` under the per-Machine registration lock so a delayed
/// handshake can never supersede a newer connection.
async fn register_current_machine_connection(
    state: &Arc<AppState>,
    handshake: &MachineHandshake,
    colocated: bool,
    (hibernation_epoch, managed_resume): (bool, bool),
    machine_command_tx: mpsc::UnboundedSender<crate::machine_protocol::MachineCommand>,
    runtime_core: UnixStream,
    hint_ws_tx: mpsc::Sender<String>,
) -> Option<(crate::machine_control::ConnectionToken, Arc<RemoteRuntime>)> {
    let hello = &handshake.hello;
    let _reg_guard = super::machine_handshake::machine_registration_lock(&hello.machine_id).await;
    if !handshake
        .store
        .control_reads()
        .machine_connection_is_current(&hello.machine_id, &handshake.challenge_id)
        .await
        .unwrap_or(false)
    {
        tracing::info!(
            machine = %hello.machine_id,
            "skipping superseded Machine handshake before registering control/runtime"
        );
        return None;
    }
    let admission = serialized_admission::latch_hello(handshake).await?;
    let connection = state.machine_control.install_negotiated(
        hello.machine_id.clone(),
        handshake.challenge_id.clone(),
        colocated,
        handshake.protocol,
        machine_command_tx,
        admission,
        (hibernation_epoch, managed_resume),
    );
    if let Some(report) = &handshake.device_report {
        let mut snapshot = report.clone();
        snapshot["_observed_at_ms"] = serde_json::json!(now_ms());
        snapshot["_capacity"] = serde_json::json!({"max_sessions":hello.capacity.max_sessions,"draining":hello.capacity.draining});
        connection.observe_device(snapshot);
    }
    let Some(runtime) = install_machine_runtime(
        state,
        hello,
        &handshake.signing_public_key,
        &connection,
        handshake.protocol,
        hibernation_epoch,
        runtime_core,
        hint_ws_tx,
    ) else {
        release_connection(state, &connection);
        return None;
    };
    observe_hello_capabilities(state, hello, &connection);
    Some((connection, runtime))
}

/// What the runtime of a Machine asks about accounts, for all of its commands.
pub(super) fn account_gates(state: &Arc<AppState>) -> crate::remote_runtime::account_gate::Gates {
    use super::provider_accounts::controls;
    crate::remote_runtime::account_gate::Gates {
        account: controls::send_gate(&state.accounts),
        recorder: controls::refusal_recorder(&state.accounts),
        brake: controls::start_brake(&state.accounts),
        hint: controls::hint_gate(&state.accounts),
        side_question: super::client_ws::side_question_gate(state),
        side_question_ends: controls::side_question::listener(&state.accounts),
    }
}

/// Installs the Machine's RemoteRuntime in the router if `connection` is still
/// current, and finishes its broker handshake over the runtime tunnel in the
/// background. Returns `None` if a newer connection already superseded this one.
#[allow(clippy::too_many_arguments)]
fn install_machine_runtime(
    state: &Arc<AppState>,
    hello: &crate::machine_protocol::MachineHello,
    signing_public_key: &str,
    connection: &crate::machine_control::ConnectionToken,
    protocol: u16,
    hibernation_epoch: bool,
    runtime_core: UnixStream,
    hint_ws_tx: mpsc::Sender<String>,
) -> Option<Arc<RemoteRuntime>> {
    let router = Arc::clone(&state.runtime_router);
    let hub = state.hub.clone();
    let provider_auth = Arc::clone(&state.provider_auth);
    let machine_snapshots = state.machine_snapshots.clone();
    let runtime_telemetry = state.observability.clone();
    let machine_id = hello.machine_id.clone();
    let generation = hello
        .components
        .iter()
        .find(|component| {
            component.id.kind == crate::machine_protocol::ComponentKind::AcpRuntime
                && component.state == crate::machine_protocol::ComponentState::Active
        })
        .map_or_else(
            || hello.host_build.clone(),
            |component| component.generation.clone(),
        );
    let label = PathBuf::from(format!("machine://{machine_id}"));
    // Install before the broker handshake finishes. Snapshot replay of
    // restored workers can take seconds; without a runtime in the router
    // every send/open in that window fails with "hawk is not connected".
    let runtime = RemoteRuntime::connecting(
        hub,
        machine_id.clone(),
        label.clone(),
        generation,
        provider_auth,
        protocol,
        hello.encryption_public_key.clone(),
        account_gates(state),
    );
    runtime.attach_connection(connection.clone());
    runtime.attach_account_admission(
        state
            .machine_control
            .account_admission_capabilities(connection)?,
    );
    runtime.attach_highwaters(router.highwaters_for(&machine_id, signing_public_key));
    runtime.set_hibernation_epoch_supported(hibernation_epoch);
    runtime.attach_telemetry(machine_id.clone(), runtime_telemetry);
    runtime.attach_service_config(state.service_config.clone());
    if protocol >= crate::machine_protocol::WRAP_UP_STEERING_PROTOCOL_VERSION {
        runtime.attach_wrap_up_hint_tx(hint_ws_tx);
    }
    if let Some(store) = state.store.as_ref() {
        runtime.attach_adoption_catalog(Arc::clone(&state.provider_catalog));
        runtime.attach_native_admission(machine_id.clone(), store.clone());
    }
    runtime.set_turn_end_listener(super::provider_accounts::controls::turn_end_listener(
        &state.accounts,
    ));
    // Finding 11: if this runtime's teardown requeue finishes after a replacement
    // runtime already connected and ran `wake_notices_for_machine`, wake the
    // dormant (`Exited`) parent now.
    let teardown_router = Arc::clone(&state.runtime_router);
    let teardown_hub = state.hub.clone();
    let teardown_machine = machine_id.clone();
    let teardown_rt = Arc::downgrade(&runtime);
    runtime.set_teardown_notice_wake(Arc::new(move |session_id: &str, completion_id: &str| {
        if let Some(current) = teardown_router.runtime(&teardown_machine)
            && !teardown_rt
                .upgrade()
                .is_some_and(|old| Arc::ptr_eq(&old, &current))
        {
            let _ = teardown_hub.wake_queued_call_notice(session_id, completion_id);
        }
    }));
    super::provider_accounts::controls::machine_connects(&state.accounts, &machine_id);
    if !router.install_if(machine_id.clone(), Arc::clone(&runtime), || {
        state.machine_control.is_current(connection)
    }) {
        runtime.disconnect();
        return None;
    }
    let handle = Arc::clone(&runtime);
    let wake_hub = state.hub.clone();
    let wake_store = state.store.clone();
    let grants = state.managed_calls.clone();
    let token = connection.clone();
    tokio::spawn(async move {
        match RemoteBootstrap::from_stream(label, runtime_core).await {
            Ok(bootstrap) => {
                if !router
                    .runtime(&machine_id)
                    .is_some_and(|current| Arc::ptr_eq(&current, &runtime))
                {
                    return;
                }
                runtime.start(bootstrap);
                // start() merges the initial worker inventory in a task and
                // publishes connected only once the merge has completed.
                tokio::spawn(wake_gateway_reconciliation(
                    token,
                    runtime.clone(),
                    grants.reconcile_grants.clone(),
                ));
                machine_snapshots.publish().await;
                if router
                    .runtime(&machine_id)
                    .is_some_and(|current| Arc::ptr_eq(&current, &runtime))
                {
                    super::managed_calls::wake_notices_for_machine(
                        &wake_hub,
                        wake_store.as_ref(),
                        &machine_id,
                    )
                    .await;
                }
            }
            Err(error) => {
                tracing::warn!(%error, machine = %machine_id, "Machine runtime handshake failed");
                router.remove_if_current(&machine_id, &runtime);
            }
        }
    });
    Some(handle)
}

fn machine_colocation(state: &AppState, handshake: &MachineHandshake) -> bool {
    // A declared connection mode is a request to be read on this host, not
    // evidence of running on it: the transport is the same TCP socket either
    // way, and a reverse proxy makes every peer look local. Require an
    // explicit permission as well, so an enrolled remote Machine cannot name
    // Controller-host paths and have them read back.
    let colocated = colocated_execution_permitted(
        handshake.connection_mode == "local",
        &handshake.hello.machine_id,
        &state.colocated_machines,
    );
    if handshake.connection_mode == "local" && !colocated {
        tracing::warn!(
            machine = %handshake.hello.machine_id,
            "Machine declared local mode without colocation permission; \
             its reads will execute on the Machine"
        );
    }
    colocated
}

pub(super) async fn wake_gateway_reconciliation(
    token: ConnectionToken,
    runtime: Arc<RemoteRuntime>,
    wake: Arc<tokio::sync::Notify>,
) {
    // The runtime publishes readiness as an atomic flag. Observe it only
    // during bootstrap, independently of snapshot publication and notice I/O.
    let mut delay = Duration::from_millis(5);
    while !token.is_retired() {
        if runtime.connected() {
            wake.notify_one();
            return;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_millis(100));
    }
}

/// A grant entry owns one retry barrier. It expires on connection replacement,
/// on acknowledgement, or at the failure deadline. Arc identity distinguishes
/// successive attempts even for an identical grant on the same connection.
pub(super) struct GatewayRetry {
    attempt: Arc<GatewayAttempt>,
    deadline: Option<Instant>,
}

pub(super) struct GatewayAttempt {
    pub connection: ConnectionToken,
    pub grant: Grant,
    delay: Duration,
}

impl GatewayRetry {
    pub fn schedule(
        slot: &mut Option<Self>,
        grant: &Grant,
        connection: ConnectionToken,
        control: &MachineControl,
        wake: &Arc<tokio::sync::Notify>,
    ) -> Option<(Arc<GatewayAttempt>, GatewayInstall)> {
        let attempt = Self::begin(slot, grant, connection)?;
        let Some(reservation) =
            control.reserve_gateway_install(&attempt.connection, &grant.parent_session_id, wake)
        else {
            // No command was sent. The previous install's release wakes us.
            *slot = None;
            return None;
        };
        Some((attempt, reservation))
    }

    pub fn pending(&self, attempt: &Arc<GatewayAttempt>) -> bool {
        Arc::ptr_eq(&self.attempt, attempt) && self.deadline.is_none()
    }

    pub fn begin(
        slot: &mut Option<Self>,
        grant: &Grant,
        connection: ConnectionToken,
    ) -> Option<Arc<GatewayAttempt>> {
        let mut delay = Duration::from_millis(250);
        if let Some(previous) = slot
            && previous.attempt.connection.same(&connection)
            && previous.attempt.grant == *grant
        {
            if Instant::now() < previous.deadline? {
                return None;
            }
            delay = (previous.attempt.delay * 2).min(Duration::from_secs(30));
        }
        let attempt = Arc::new(GatewayAttempt {
            connection,
            grant: grant.clone(),
            delay,
        });
        *slot = Some(Self {
            attempt: attempt.clone(),
            deadline: None,
        });
        Some(attempt)
    }

    pub fn finish(
        slot: &mut Option<Self>,
        attempt: &Arc<GatewayAttempt>,
        installed_on: &mut Option<ConnectionToken>,
        acknowledged: bool,
    ) -> Option<Instant> {
        let retry = slot.as_mut()?;
        if !retry.pending(attempt) {
            return None;
        }
        if attempt.connection.is_retired() {
            *slot = None;
        } else if acknowledged {
            *installed_on = Some(attempt.connection.clone());
            *slot = None;
        } else {
            let deadline = Instant::now() + attempt.delay;
            retry.deadline = Some(deadline);
            return Some(deadline);
        }
        None
    }
}

impl GatewayAttempt {
    pub async fn install(
        &self,
        control: &MachineControl,
        service: &str,
        reservation: GatewayInstall,
        still_registered: impl FnOnce() -> bool,
    ) -> bool {
        use crate::machine_protocol::execution::{Action, Request, Response};
        let _permit = reservation.acquire().await;
        if !still_registered() {
            return false;
        }
        let request = Request {
            service_id: service.to_owned(),
            machine_id: self.connection.machine_id().to_owned(),
            action: Action::InstallCallGateway {
                grant: self.grant.clone(),
            },
        };
        matches!(
            control
                .execution_request_bound(&self.connection, None, request)
                .await,
            Ok(Response::CallGateway)
        )
    }
}

pub(super) async fn execution_action(
    state: &AppState,
    machine: &str,
    action: execution::Action,
) -> Result<execution::Response, String> {
    state
        .machine_control
        .execution_request(
            machine,
            execution::Request {
                service_id: state.service_id.clone(),
                machine_id: machine.to_owned(),
                action,
            },
        )
        .await
}

pub(super) fn revoke_gateway(state: &Arc<AppState>, machine: String, grant: Grant) {
    // The grant is already gone from the registry, so every action that
    // still reaches its gateway is refused. Removing the context file
    // is cleanup, not the security boundary.
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let _ = execution_action(
            &state,
            &machine,
            execution::Action::RevokeCallGateway { grant },
        )
        .await;
    });
}

pub(super) fn gateway_grant(parent: String, mcp: bool) -> Grant {
    Grant {
        grant_id: cowboy::model::short_id::mint_m("grant"),
        parent_session_id: parent,
        // Every admitted Machine speaks the Agent API and
        // action protocols (MACHINE_PROTOCOL_FLOOR).
        agent_api: true,
        agent_actions: true,
        // Exact ready launch proves the pinned CLI probe completed.
        mcp,
    }
}

#[cfg(test)]
mod runtime_delivery_tests {
    use super::*;
    use crate::runtime_wire::Frame;
    use tokio::io::AsyncReadExt as _;
    use tokio::time::{Duration, Instant};

    #[tokio::test(start_paused = true)]
    async fn wedged_partial_header_ends_stream_before_next_frame() {
        let (mut peer, writer) = tokio::io::duplex(2);
        let (tx, rx) = delivery_queue();
        let expected = RuntimePacket::encode(Frame::Heartbeat).await.unwrap();
        for _ in 0..2 {
            queue_runtime_packet(&tx, Frame::Heartbeat).await.unwrap();
        }
        let start = Instant::now();
        let result =
            runtime_writer_loop(writer, rx, PumpObservation::default(), "test".into()).await;
        assert!(result.unwrap_err().to_string().contains("no progress"));
        assert_eq!(start.elapsed(), Duration::from_secs(30));
        let mut sent = Vec::new();
        peer.read_to_end(&mut sent).await.unwrap();
        assert_eq!(sent, &expected.wire[..2]);
    }

    #[tokio::test(start_paused = true)]
    async fn pending_delivery_survives_outbound_control_and_resumes_socket_in_order() {
        let (tx, mut rx) = delivery_queue();
        let packet = RuntimePacket::encode(Frame::Heartbeat).await.unwrap();
        // Reserve both maximum-sized byte allowances with tiny test payloads.
        for _ in 0..2 {
            tx.send(0, crate::runtime_wire::MAX_FRAME_BYTES)
                .await
                .unwrap();
        }
        let mut pending: VecDeque<PendingDelivery<'_>> = VecDeque::new();
        pending.push_back(Box::pin(tx.send(1, packet.wire.len())));
        let (_commands, mut commands) = mpsc::unbounded_channel();
        let (outbound, mut frames) = mpsc::channel(1);
        let mut socket = futures::stream::iter([Ok(Message::Ping(Vec::new().into()))]);
        assert!(matches!(
            next_machine_io_event(&mut commands, &mut frames, &mut socket, &mut pending).await,
            MachineIoEvent::Socket(Some(Ok(Message::Ping(_))))
        ));
        assert_eq!(pending.len(), 1);
        pending.push_back(Box::pin(tx.send(2, packet.wire.len())));
        outbound.send(Frame::Heartbeat).await.unwrap();
        assert!(matches!(
            next_machine_io_event(&mut commands, &mut frames, &mut socket, &mut pending).await,
            MachineIoEvent::RuntimeFrame(Some(frame)) if *frame == Frame::Heartbeat
        ));
        assert_eq!(pending.len(), 2);
        assert_eq!(rx.recv().await, Some(0));
        assert!(matches!(
            next_machine_io_event(&mut commands, &mut frames, &mut socket, &mut pending).await,
            MachineIoEvent::Socket(None)
        ));
        assert!(pending.is_empty());
        assert_eq!(rx.recv().await, Some(0));
        assert_eq!(rx.recv().await, Some(1));
        assert_eq!(rx.recv().await, Some(2));
    }
}
