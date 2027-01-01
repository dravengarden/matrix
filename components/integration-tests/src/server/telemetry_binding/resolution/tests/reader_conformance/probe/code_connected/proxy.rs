//! Byte-preserving relay: hold an actual correlated reply, never synthesize it.
use super::*;
use crate::egress_observation::{GOOGLE_REFRESH_CAP, PREFIX};
use crate::machine_protocol::{
    BACKGROUND_COMMANDS_PROTOCOL_VERSION, WORKFLOWS_PROTOCOL_VERSION, background_command, execution,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Notify, watch};

// Includes the bounded 256 KiB core file page and its JSON/frame envelope.
// Fixture text is explicit ASCII plus one non-BMP scalar, not arbitrary input.
const MAX_FRAME_BYTES: usize = 512 * 1024;
const WORKTREE_INSPECT: &str = "worktreeInspect";
const BACKGROUND_RECONCILE: &str = "backgroundReconcile";

#[derive(Clone, Default, Serialize)]
pub(super) struct Counts {
    pub connections: u32,
    pub configurations: u32,
    /// Every protocol the supplied pair actually negotiated. The relay admits
    /// an older negotiation so a pre-fix Controller reaches the product checks
    /// instead of being rejected at the handshake; acceptance still requires
    /// the exact current protocol.
    pub protocols: Vec<u16>,
    pub commands: BTreeMap<String, u32>,
    pub session_root_observations: u32,
    pub session_root_verifications: u32,
    /// Connection maintenance must not satisfy any Code command-count assertion.
    pub background_reconcile_requests: u32,
    pub background_reconcile_replies: u32,
    pub worktree_inspections: u32,
    pub worktree_inspection_replies: u32,
    /// Correlated Code, installation and Session-root replies; excludes maintenance.
    pub replies: u32,
    pub held_replies: u32,
    pub discarded_replies: u32,
    pub cuts: u32,
}

#[derive(Clone)]
pub(super) struct Gate {
    reached: Arc<Notify>,
    resume: Arc<Notify>,
    budget: Duration,
    discarded: Arc<AtomicBool>,
}
impl Gate {
    pub async fn held(&self) -> Result<(), Failure> {
        tokio::time::timeout(self.budget, self.reached.notified())
            .await
            .map_err(|_| Failure::Timeout)
    }
    pub fn release(&self) {
        self.resume.notify_one();
    }
    pub fn discard(&self) {
        self.discarded.store(true, Ordering::Release);
        self.release();
    }
}

#[derive(Default)]
struct Record {
    counts: Counts,
    pending: BTreeMap<String, String>,
    hold: Option<(&'static str, Gate)>,
    failure: Option<Failure>,
    generation: Option<String>,
    configured: bool,
    negotiated_protocol: Option<u16>,
    awaiting_invalidation: bool,
}

impl Record {
    fn supports(&self, minimum: u16) -> bool {
        self.negotiated_protocol
            .is_some_and(|protocol| protocol >= minimum)
    }

    fn reset_negotiation(&mut self) -> Result<(), Failure> {
        self.negotiated_protocol = None;
        self.awaiting_invalidation = false;
        // An outstanding sweep cannot be answered on a different connection.
        check(
            self.counts.background_reconcile_requests == self.counts.background_reconcile_replies
                && self.counts.worktree_inspections == self.counts.worktree_inspection_replies,
        )
    }

    fn command(&mut self, id: String, kind: &str) -> Result<(), Failure> {
        check(self.pending.len() < 32 && !self.pending.contains_key(&id))?;
        self.pending.insert(id, kind.into());
        match kind {
            "sessionRootObserve" => self.counts.session_root_observations += 1,
            "sessionRootVerify" => self.counts.session_root_verifications += 1,
            WORKTREE_INSPECT => self.counts.worktree_inspections += 1,
            BACKGROUND_RECONCILE => self.counts.background_reconcile_requests += 1,
            _ => *self.counts.commands.entry(kind.into()).or_default() += 1,
        }
        Ok(())
    }
    fn reply(&mut self, id: &str) -> Result<Option<Gate>, Failure> {
        // A generic Code/installation receipt cannot complete maintenance.
        check(
            self.pending
                .get(id)
                .is_some_and(|kind| kind != BACKGROUND_RECONCILE && kind != WORKTREE_INSPECT),
        )?;
        let kind = self.pending.remove(id).ok_or(Failure::WrongObservation)?;
        self.counts.replies += 1;
        if self
            .hold
            .as_ref()
            .is_some_and(|(expected, _)| *expected == kind)
        {
            self.counts.held_replies += 1;
            return Ok(Some(self.hold.take().unwrap().1));
        }
        Ok(None)
    }

    fn background_reconcile_reply(
        &mut self,
        id: &str,
        response: &background_command::Response,
    ) -> Result<(), Failure> {
        check(
            self.supports(BACKGROUND_COMMANDS_PROTOCOL_VERSION)
                && self
                    .pending
                    .get(id)
                    .is_some_and(|kind| kind == BACKGROUND_RECONCILE)
                && matches!(
                    response,
                    background_command::Response::Reconciled { entries, all_manifests }
                    if entries.is_empty() && all_manifests.is_empty()
                ),
        )?;
        self.pending.remove(id);
        self.counts.background_reconcile_replies += 1;
        Ok(())
    }
}

pub(super) struct Proxy {
    pub address: std::net::SocketAddr,
    record: Arc<parking_lot::Mutex<Record>>,
    cut: watch::Sender<u32>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Proxy {
    pub async fn start(upstream: std::net::SocketAddr) -> Result<Self, Failure> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| Failure::Setup)?;
        let address = listener.local_addr().map_err(|_| Failure::Setup)?;
        let record = Arc::new(parking_lot::Mutex::new(Record::default()));
        let observed = record.clone();
        let (cut, mut signal) = watch::channel(0);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let result = tokio::time::timeout(Duration::from_secs(4), async {
                    let config = WebSocketConfig::default()
                        .max_message_size(Some(MAX_FRAME_BYTES))
                        .max_frame_size(Some(MAX_FRAME_BYTES));
                    let machine = tokio_tungstenite::accept_async_with_config(stream, Some(config))
                        .await
                        .ok()?;
                    let (controller, _) = tokio_tungstenite::connect_async(format!(
                        "ws://{upstream}/api/machine/connect"
                    ))
                    .await
                    .ok()?;
                    Some((machine, controller))
                })
                .await;
                let Ok(Some((mut machine, mut controller))) = result else {
                    continue;
                };
                {
                    let mut record = observed.lock();
                    if let Err(error) = record.reset_negotiation() {
                        record.failure = Some(error);
                        continue;
                    }
                }
                signal.borrow_and_update();
                loop {
                    let (from_machine, message) = tokio::select! {
                        _ = signal.changed() => break,
                        frame = machine.next() => (true, frame),
                        frame = controller.next() => (false, frame),
                    };
                    let Some(Ok(message)) = message else { break };
                    if matches!(message, Message::Close(_)) {
                        break;
                    }
                    let decision = inspect(&message, from_machine, &mut observed.lock());
                    match decision {
                        Err(error) => {
                            let mut record = observed.lock();
                            if record.failure.is_none() {
                                eprintln!(
                                    "stage=relay frame={} error={error:?}",
                                    rejected_kind(&message)
                                );
                                record.failure = Some(error);
                            }
                            break;
                        }
                        Ok(Some(gate)) => {
                            gate.reached.notify_one();
                            if tokio::time::timeout(DEADLINE, gate.resume.notified())
                                .await
                                .is_err()
                            {
                                observed.lock().failure = Some(Failure::Timeout);
                                break;
                            }
                            if gate.discarded.load(Ordering::Acquire) {
                                // Drop only this actual correlated reply. Never
                                // manufacture failure/success or shorten a timeout.
                                observed.lock().counts.discarded_replies += 1;
                                continue;
                            }
                        }
                        Ok(None) => {}
                    }
                    let sent = if from_machine {
                        tokio::time::timeout(Duration::from_secs(2), controller.send(message)).await
                    } else {
                        tokio::time::timeout(Duration::from_secs(2), machine.send(message)).await
                    };
                    if !matches!(sent, Ok(Ok(()))) {
                        break;
                    }
                }
            }
        });
        Ok(Self {
            address,
            record,
            cut,
            task,
        })
    }

    pub fn counts(&self) -> Result<Counts, Failure> {
        let record = self.record.lock();
        if let Some(failure) = record.failure {
            return Err(failure);
        }
        Ok(record.counts.clone())
    }
    pub fn snapshot(&self) -> Counts {
        self.record.lock().counts.clone()
    }
    pub fn hold(&self, kind: &'static str) -> Result<Gate, Failure> {
        let mut record = self.record.lock();
        check(
            record.hold.is_none()
                && [
                    "coreFile",
                    "bufferLanguage",
                    "bufferHover",
                    "bufferNavigate",
                    "bufferSymbols",
                    "openBufferLease",
                    "queryBufferLease",
                    "readBufferLease",
                    "releaseBufferLease",
                    "installationStep",
                    "codeSyncApply",
                    "codeSyncQuery",
                    "codeSyncRetire",
                    "codeNavigationExecute",
                    "codeNavigationQuery",
                    "codeNavigationDestination",
                    "codeNavigationRelease",
                    "coreSwapFile",
                    "coreSessionFile",
                    "coreColocatedFile",
                ]
                .contains(&kind),
        )?;
        let gate = Gate {
            reached: Arc::default(),
            resume: Arc::default(),
            discarded: Arc::default(),
            // Installation includes two signed executable probes and a native
            // readiness probe; it has the product's original 90-second budget.
            // The shorter ordinary read deadline is not an install deadline.
            budget: if kind == "installationStep" {
                Duration::from_secs(90)
            } else {
                DEADLINE
            },
        };
        record.hold = Some((kind, gate.clone()));
        Ok(gate)
    }
    pub fn cut(&self) -> Result<(), Failure> {
        let mut record = self.record.lock();
        check(record.pending.is_empty() && record.hold.is_none())?;
        record.counts.cuts += 1;
        self.cut.send_modify(|value| *value += 1);
        Ok(())
    }
    pub async fn finish(&mut self) -> Result<(), Failure> {
        self.task.abort();
        match (&mut self.task).await {
            Err(error) if error.is_cancelled() => Ok(()),
            _ => Err(Failure::Cleanup),
        }
    }
}

// Classify rejected messages with closed labels only. Never render input
// strings or Serde errors, which can include a peer-supplied value.
fn rejected_kind(message: &Message) -> &'static str {
    let Message::Text(text) = message else {
        return "control_or_binary";
    };
    match serde_json::from_str::<MachineFrame>(text) {
        Ok(MachineFrame::Command {
            command: MachineCommand::Execution { .. },
        }) => "execution",
        Ok(MachineFrame::Command { .. }) => "command",
        Ok(MachineFrame::Event {
            event: MachineEvent::ExecutionResponse { .. },
        }) => "execution_response",
        Ok(MachineFrame::Event { .. }) => "event",
        Ok(MachineFrame::Runtime { .. }) => "runtime",
        Ok(_) => "handshake_or_heartbeat",
        Err(_) => "undecoded_text",
    }
}

#[test]
fn relay_diagnostic_never_reflects_unknown_or_malformed_input() {
    for raw in [
        r#"{"type":"arbitrary"}"#,
        r#"{"type":"event","event":false}"#,
    ] {
        assert_eq!(rejected_kind(&Message::text(raw)), "undecoded_text");
    }
}

fn inspect(
    message: &Message,
    from_machine: bool,
    record: &mut Record,
) -> Result<Option<Gate>, Failure> {
    // The resident egress extension precedes JSON MachineFrame decoding.
    // No floor or route monitor is installed in this loopback fixture, so
    // only a challenged, empty invalidation can travel back to the Controller.
    if let Message::Ping(bytes) = message
        && let Some(nonce) = bytes.strip_prefix(PREFIX.as_bytes())
    {
        check(!from_machine && record.negotiated_protocol.is_some())?;
        if bytes.as_ref() != GOOGLE_REFRESH_CAP.as_bytes() {
            check(nonce.len() == 32 && nonce.iter().all(u8::is_ascii_hexdigit))?;
            record.awaiting_invalidation = true;
        }
        return Ok(None);
    }
    let Message::Text(text) = message else {
        check(matches!(message, Message::Ping(_) | Message::Pong(_)))?;
        return Ok(None);
    };
    check(text.len() <= MAX_FRAME_BYTES)?;
    if text.as_str() == PREFIX {
        check(from_machine && record.awaiting_invalidation)?;
        record.awaiting_invalidation = false;
        return Ok(None);
    }
    let frame: MachineFrame = serde_json::from_str(text).map_err(|_| Failure::FrameDecode)?;
    match frame {
        MachineFrame::Command { command } if !from_machine => command_frame(command, record)?,
        MachineFrame::Event { event } if from_machine => match event {
            MachineEvent::AdapterResponse { request_id, .. }
            | MachineEvent::PluginInstallationTarget { request_id, .. }
            | MachineEvent::PluginInstallationStep { request_id, .. }
            | MachineEvent::PluginUninstallRecovery { request_id, .. }
            | MachineEvent::PluginUninstallStep { request_id, .. }
            | MachineEvent::CommandResult { request_id, .. } => {
                return record.reply(&request_id);
            }
            MachineEvent::Inventory { .. }
            | MachineEvent::PluginInventory { .. }
            | MachineEvent::HostResources { .. } => {}
            // These passive capability reports are emitted as soon as the
            // Machine attaches to the negotiated connection, possibly before
            // the separate runtime generation configuration. They do not
            // authorize any workload command, reply, or terminal event.
            MachineEvent::BackgroundCommandCapability { .. }
                if record.supports(BACKGROUND_COMMANDS_PROTOCOL_VERSION) => {}
            MachineEvent::WorkflowCapability { .. }
                if record.supports(WORKFLOWS_PROTOCOL_VERSION) => {}
            MachineEvent::ExecutionResponse {
                request_id,
                response,
            } => {
                check(
                    record.supports(execution::WORKTREE_CLEANUP_PROTOCOL)
                        && record
                            .pending
                            .get(&request_id)
                            .is_some_and(|kind| kind == WORKTREE_INSPECT)
                        && matches!(response.as_ref(), execution::Response::Worktrees { candidates } if candidates.is_empty()),
                )?;
                record.pending.remove(&request_id);
                record.counts.worktree_inspection_replies += 1;
            }
            MachineEvent::BackgroundCommandResponse {
                request_id,
                response,
            } => {
                record.background_reconcile_reply(&request_id, &response)?;
            }
            _ => return Err(Failure::WrongObservation),
        },
        other => handshake(other, from_machine, record)?,
    }
    Ok(None)
}

fn command_frame(command: MachineCommand, record: &mut Record) -> Result<(), Failure> {
    match command {
        // The Controller inventories worktrees after its initial purge grace.
        // This fixture has no published Session worktrees and never reclaims any.
        MachineCommand::Execution {
            request_id,
            request,
        } if record.supports(execution::WORKTREE_CLEANUP_PROTOCOL)
            && request.service_id == SERVICE
            && request.machine_id == MACHINE
            && matches!(
                request.action,
                execution::Action::WorktreeCleanup {
                    operation: execution::CleanupOperation::Inspect { session_id: None }
                }
            ) =>
        {
            record.command(request_id, WORKTREE_INSPECT)
        }
        // Protocol 57+ Controllers sweep manifests on every connection.
        // Our private fixture has no background jobs: admit only the empty
        // expected set (no tombstoning) and require an empty inventory reply.
        MachineCommand::BackgroundCommand {
            request_id,
            request,
        } if record.supports(BACKGROUND_COMMANDS_PROTOCOL_VERSION)
            && matches!(
                request.as_ref(),
                background_command::Command::Reconcile { expected_ids, include_all_manifests: true }
                if expected_ids.is_empty()
            ) =>
        {
            record.command(request_id, BACKGROUND_RECONCILE)
        }
        MachineCommand::CodeBufferNavigation {
            request_id,
            request,
        } => {
            use crate::machine_protocol::code_buffer_navigation::Action;
            request.validate().map_err(|_| Failure::WrongObservation)?;
            check(request.service_id == SERVICE && request.machine_id == MACHINE)?;
            let kind = match request.action {
                Action::Prepare { .. } => "codeNavigationPrepare",
                Action::Execute { .. } => "codeNavigationExecute",
                Action::Query { .. } => "codeNavigationQuery",
                Action::Release { .. } => "codeNavigationRelease",
                Action::PrepareDestination { .. } => "codeNavigationDestination",
            };
            record.command(request_id, kind)
        }
        MachineCommand::CodeBufferSync {
            request_id,
            request,
        } => {
            use crate::machine_protocol::code_buffer_sync::Action;
            request.validate().map_err(|_| Failure::WrongObservation)?;
            check(request.service_id == SERVICE && request.machine_id == MACHINE)?;
            let kind = match request.action {
                Action::Prepare { .. } => "codeSyncPrepare",
                Action::Apply { .. } => "codeSyncApply",
                Action::Query { .. } => "codeSyncQuery",
                Action::Retire { .. } => "codeSyncRetire",
            };
            record.command(request_id, kind)
        }
        // Correlated like any other command so its acknowledgement cannot be
        // an unsolicited event. It carries no path, payload or effect.
        MachineCommand::RefreshInventory { request_id } => {
            record.command(request_id, "refreshInventory")
        }
        MachineCommand::ObservePluginInstallation { request_id, query } => {
            check(
                query.service_id == SERVICE
                    && query.machine_id == MACHINE
                    && query.plugin_id == "zed",
            )?;
            record.command(request_id, "installationObservation")
        }
        MachineCommand::InstallPluginStep {
            request_id,
            step,
            plugin,
        } => {
            check(
                step.service_id == SERVICE
                    && step.machine_id == MACHINE
                    && step.plugin_id == "zed"
                    && step.operation_id == "connected-code-install"
                    && step.plugin_kind == plugin_sdk::PluginKind::CodeIntelligence
                    && step.matches_envelope(&plugin),
            )?;
            step.validate().map_err(|_| Failure::WrongObservation)?;
            record.command(request_id, "installationStep")
        }
        MachineCommand::AdapterRequest {
            request_id,
            adapter,
            payload,
            workspace_incarnation,
        } => {
            // Only the core Code reader may carry a Machine-minted root
            // identity, and only as a bounded opaque token.
            check(workspace_incarnation.as_ref().is_none_or(|value| {
                adapter == "code"
                    && !value.is_empty()
                    && value.len() <= crate::machine_protocol::MAX_WORKSPACE_INCARNATION_BYTES
                    && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
            }))?;
            let carried = workspace_incarnation.is_some();
            let payload = if adapter == crate::machine_protocol::session_code::ADAPTER {
                check(!carried)?;
                let request: crate::machine_protocol::session_code::Request =
                    serde_json::from_value(payload).map_err(|_| Failure::WrongObservation)?;
                use crate::machine_protocol::session_code::Request;
                let root = match &request {
                    Request::Observe { root }
                    | Request::Verify { root, .. }
                    | Request::Read { root, .. } => root,
                };
                check(
                    Path::new(root).is_absolute()
                        && (root.ends_with("/workspace") || root.ends_with(root_identity::ROOT)),
                )?;
                match request {
                    Request::Observe { .. } => {
                        return record.command(request_id, "sessionRootObserve");
                    }
                    Request::Verify { incarnation, .. } => {
                        check(
                            incarnation.len() == 32
                                && incarnation.bytes().all(|b| b.is_ascii_hexdigit()),
                        )?;
                        return record.command(request_id, "sessionRootVerify");
                    }
                    Request::Read {
                        root,
                        incarnation,
                        operation,
                    } => {
                        check(
                            incarnation.len() == 32
                                && incarnation.bytes().all(|b| b.is_ascii_hexdigit()),
                        )?;
                        let mut operation = operation
                            .as_object()
                            .ok_or(Failure::WrongObservation)?
                            .clone();
                        check(!operation.contains_key("root"))?;
                        operation.insert("root".into(), Value::String(root));
                        Value::Object(operation)
                    }
                }
            } else {
                payload
            };
            let kind = if adapter == "zed" {
                let kind = payload["type"].as_str().ok_or(Failure::WrongObservation)?;
                if language_reads::COMMANDS.contains(&kind) {
                    // Only the named pre-opened fixture; no generic path/native
                    // resource admission has been added to this relay.
                    check(payload["path"] == language_reads::FILE)?;
                    check(payload["worktree"].as_str().is_some_and(|root| {
                        std::path::Path::new(root).is_absolute() && root.ends_with("/workspace")
                    }))?;
                } else {
                    check(
                        [
                            "ensureWorktree",
                            "bufferLeaseSupport",
                            "prepareBuffer",
                            "openBufferLease",
                            "queryBufferLease",
                            "releaseBufferLease",
                            "bufferLeaseContentSupport",
                            "bufferLeaseTextSupport",
                            "readBufferLease",
                        ]
                        .contains(&kind),
                    )?;
                }
                kind
            } else {
                // Core file/manifest reader only. Never Agent/runtime commands.
                check(
                    adapter == "code" || adapter == crate::machine_protocol::session_code::ADAPTER,
                )?;
                let request: crate::code_adapter::CodeAdapterRequest =
                    serde_json::from_value(payload.clone())
                        .map_err(|_| Failure::WrongObservation)?;
                match request.operation {
                    crate::code_adapter::CodeOperation::Manifest => "coreManifest",
                    crate::code_adapter::CodeOperation::File { path, .. }
                        if path == read_routes::FILE =>
                    {
                        "coreFile"
                    }
                    crate::code_adapter::CodeOperation::File { path, .. }
                        if path == session_root::FILE
                            && request.root.ends_with(root_identity::ROOT) =>
                    {
                        "coreSessionFile"
                    }
                    // The separate advertised root used only for the
                    // Machine-owned root identity check.
                    crate::code_adapter::CodeOperation::File { path, .. }
                        if path == root_identity::FILE
                            && request.root.ends_with(root_identity::ROOT) =>
                    {
                        "coreSwapFile"
                    }
                    // The colocated root. Seeing this at all means the read
                    // was executed by the Machine, which only happens once the
                    // Controller's permission is withdrawn.
                    crate::code_adapter::CodeOperation::File { path, .. }
                        if path == colocated::FILE && request.root.ends_with(colocated::ROOT) =>
                    {
                        "coreColocatedFile"
                    }
                    _ => return Err(Failure::WrongObservation),
                }
            };
            // A Session-route read has no advertised root, so it must never
            // borrow a Workspace observation's identity. The converse is NOT
            // enforced here: a pre-fix Controller carries nothing, and must
            // reach the product check rather than be refused by the relay.
            check(!carried || matches!(kind, "coreSwapFile" | "coreColocatedFile"))?;
            record.command(request_id, kind)
        }
        MachineCommand::QueryPluginUninstallStep { request_id, step }
        | MachineCommand::QueryPluginUninstallRecovery { request_id, step } => {
            check(
                step.service_id == SERVICE && step.machine_id == MACHINE && step.plugin_id == "zed",
            )?;
            record.command(request_id, "uninstallObservation")
        }
        MachineCommand::UninstallPluginStep { request_id, step } => {
            check(
                step.service_id == SERVICE && step.machine_id == MACHINE && step.plugin_id == "zed",
            )?;
            record.command(request_id, "uninstallStep")
        }
        _ => Err(Failure::WrongObservation),
    }
}

fn handshake(frame: MachineFrame, from_machine: bool, record: &mut Record) -> Result<(), Failure> {
    use crate::runtime_wire::{CoreCommand, Frame};
    match frame {
        MachineFrame::Challenge {
            proof_version: 3, ..
        } if !from_machine => {
            record.reset_negotiation()?;
        }
        MachineFrame::Hello { hello }
            if from_machine
                && hello.machine_id == MACHINE
                && hello.challenge_signature.is_some()
                && hello.encryption_public_key.is_some()
                // The supplied Machine must be capable of owning root
                // identities even when the supplied Controller is not.
                && hello.min_protocol <= 21
                && hello.max_protocol >= 22 =>
        {
            record.generation = Some(
                hello
                    .components
                    .iter()
                    .find(|component| {
                        component.id.kind == crate::machine_protocol::ComponentKind::AcpRuntime
                            && component.state == crate::machine_protocol::ComponentState::Active
                    })
                    .map_or(hello.host_build, |component| component.generation.clone()),
            );
            record.configured = false;
            record.reset_negotiation()?;
        }
        MachineFrame::Welcome {
            protocol,
            desired_components,
            ..
        } if !from_machine
            && desired_components.is_empty()
            && (21..=crate::machine_protocol::MACHINE_PROTOCOL_VERSION).contains(&protocol) =>
        {
            record.negotiated_protocol = Some(protocol);
            record.counts.connections += 1;
            record.counts.protocols.push(protocol);
        }
        MachineFrame::Runtime { frame } => match frame {
            Frame::CoreCommand {
                command:
                    CoreCommand::SetDesiredGeneration {
                        generation,
                        worker_command: None,
                    },
            } if !from_machine
                && !record.configured
                && record.generation.as_ref() == Some(&generation) =>
            {
                record.configured = true;
                record.counts.configurations += 1;
            }
            Frame::Hello {
                session_id: None, ..
            }
            | Frame::CrashedDrainCompleted { .. }
            | Frame::CrashedDrainAborted { .. }
            | Frame::CrashedWorkerDrained { .. }
            | Frame::Heartbeat => {}
            Frame::Welcome { workers, .. } if workers.is_empty() => {}
            _ => return Err(Failure::WrongObservation),
        },
        MachineFrame::Heartbeat { .. } => {}
        _ => return Err(Failure::UnexpectedHandshake),
    }
    Ok(())
}

#[tokio::test]
async fn relay_only_forwards_a_challenged_empty_machine_invalidation() {
    let mut controller = crate::project_placement::EgressConnection::new(
        MACHINE,
        "fixture",
        crate::machine_transport::RetirementFence::new(),
        String::new(),
    );
    let challenge = Message::Ping(controller.issue_now().into());
    let capability = Message::Ping(controller.take_capability_ping().unwrap().into());
    let invalidation = Message::text(PREFIX);
    let mut record = Record::default();
    assert!(inspect(&challenge, false, &mut record).is_err());
    record.negotiated_protocol = Some(crate::machine_protocol::MACHINE_PROTOCOL_VERSION);
    assert!(inspect(&capability, false, &mut record).unwrap().is_none());
    assert!(inspect(&challenge, true, &mut record).is_err());
    for nonce in ["short", "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"] {
        let malformed = Message::Ping(format!("{PREFIX}{nonce}").into_bytes().into());
        assert!(inspect(&malformed, false, &mut record).is_err());
    }
    assert!(inspect(&invalidation, true, &mut record).is_err());
    assert!(inspect(&challenge, false, &mut record).unwrap().is_none());
    assert!(inspect(&invalidation, false, &mut record).is_err());
    for malformed in [
        format!("{PREFIX}{{}}"),
        format!("{PREFIX}unknown"),
        r#"{"type":"unknown"}"#.into(),
        r#"{"type":"heartbeat","sent_at_ms":false}"#.into(),
    ] {
        assert!(matches!(
            inspect(&Message::text(malformed), true, &mut record),
            Err(Failure::FrameDecode)
        ));
    }
    assert!(inspect(&invalidation, true, &mut record).unwrap().is_none());
    assert!(controller.consume(PREFIX, 1));
    assert!(inspect(&invalidation, true, &mut record).is_err());
    assert!(record.pending.is_empty());
    assert_eq!(record.counts.replies, 0);
    assert!(!record.configured);
    inspect(&challenge, false, &mut record).unwrap();
    record.reset_negotiation().unwrap();
    assert!(inspect(&invalidation, true, &mut record).is_err());
}

#[test]
fn relay_only_accepts_an_empty_correlated_worktree_inventory() {
    use execution::{Action, CleanupOperation, Response, WORKTREE_CLEANUP_PROTOCOL};
    let inspect_all = || Action::WorktreeCleanup {
        operation: CleanupOperation::Inspect { session_id: None },
    };
    let command = |service: &str, machine: &str, action| MachineCommand::Execution {
        request_id: "inspect".into(),
        request: Box::new(execution::Request {
            service_id: service.into(),
            machine_id: machine.into(),
            action,
        }),
    };
    let event = |id: &str, response| {
        Message::text(
            serde_json::to_string(&MachineFrame::Event {
                event: MachineEvent::ExecutionResponse {
                    request_id: id.into(),
                    response: Box::new(response),
                },
            })
            .unwrap(),
        )
    };
    let empty = || Response::Worktrees { candidates: vec![] };
    let candidate = execution::WorktreeCandidate {
        session_id: SESSION.into(),
        runtime: "fixture".into(),
        incarnation: "fixture".into(),
        root_identity: "fixture".into(),
        journaled: true,
    };
    let mut record = Record {
        negotiated_protocol: Some(WORKTREE_CLEANUP_PROTOCOL - 1),
        ..Default::default()
    };
    assert!(command_frame(command(SERVICE, MACHINE, inspect_all()), &mut record).is_err());
    record.negotiated_protocol = Some(WORKTREE_CLEANUP_PROTOCOL);
    for invalid in [
        command("other", MACHINE, inspect_all()),
        command(SERVICE, "other", inspect_all()),
        command(SERVICE, MACHINE, Action::Inventory),
        command(
            SERVICE,
            MACHINE,
            Action::WorktreeCleanup {
                operation: CleanupOperation::Inspect {
                    session_id: Some(SESSION.into()),
                },
            },
        ),
        command(
            SERVICE,
            MACHINE,
            Action::WorktreeCleanup {
                operation: CleanupOperation::Reclaim {
                    candidate: candidate.clone(),
                },
            },
        ),
    ] {
        assert!(command_frame(invalid, &mut record).is_err());
    }
    let reply = event("inspect", empty());
    assert!(inspect(&reply, true, &mut record).is_err());
    command_frame(command(SERVICE, MACHINE, inspect_all()), &mut record).unwrap();
    assert!(record.reply("inspect").is_err());
    assert!(inspect(&reply, false, &mut record).is_err());
    assert!(inspect(&event("other", empty()), true, &mut record).is_err());
    assert!(
        inspect(
            &event("inspect", Response::CleanupAccepted),
            true,
            &mut record
        )
        .is_err()
    );
    assert!(
        inspect(
            &event(
                "inspect",
                Response::Worktrees {
                    candidates: vec![candidate]
                }
            ),
            true,
            &mut record
        )
        .is_err()
    );
    assert!(inspect(&reply, true, &mut record).unwrap().is_none());
    assert!(inspect(&reply, true, &mut record).is_err());
    assert!(record.pending.is_empty());
    assert!(record.counts.commands.is_empty());
    assert_eq!(record.counts.replies, 0);
    assert_eq!(record.counts.worktree_inspections, 1);
    assert_eq!(record.counts.worktree_inspection_replies, 1);
}

#[test]
fn relay_capabilities_are_only_machine_observations_after_protocol_negotiation() {
    for (event, minimum) in [
        (
            MachineEvent::BackgroundCommandCapability {
                capability: Default::default(),
                observed_at_ms: 1,
            },
            BACKGROUND_COMMANDS_PROTOCOL_VERSION,
        ),
        (
            MachineEvent::WorkflowCapability {
                capability: Default::default(),
                observed_at_ms: 1,
            },
            WORKFLOWS_PROTOCOL_VERSION,
        ),
    ] {
        let message = Message::text(serde_json::to_string(&MachineFrame::Event { event }).unwrap());
        let welcome = |protocol| MachineFrame::Welcome {
            protocol,
            controller_epoch: 1,
            heartbeat_interval_ms: 1000,
            desired_components: vec![],
        };
        let mut record = Record::default();
        assert!(inspect(&message, true, &mut record).is_err());
        handshake(welcome(minimum - 1), false, &mut record).unwrap();
        assert!(inspect(&message, true, &mut record).is_err());
        handshake(welcome(minimum), false, &mut record).unwrap();
        assert!(inspect(&message, false, &mut record).is_err());
        assert!(inspect(&message, true, &mut record).unwrap().is_none());
        // An early capability advertisement is not runtime configuration or
        // evidence of a correlated Code command/reply.
        assert!(!record.configured);
        assert_eq!(record.counts.configurations, 0);
        assert!(record.counts.commands.is_empty());
        assert_eq!(record.counts.replies, 0);
        assert!(record.pending.is_empty());
        handshake(
            MachineFrame::Challenge {
                challenge_id: "next-connection".into(),
                nonce: "fixture".into(),
                expires_at_ms: 1,
                proof_version: 3,
            },
            false,
            &mut record,
        )
        .unwrap();
        assert!(inspect(&message, true, &mut record).is_err());
    }
}

#[test]
fn relay_background_reconciliation_is_empty_correlated_and_separate_from_code() {
    use background_command::{Command, ReconcileEntry, Response};
    let request = |request| {
        Message::text(
            serde_json::to_string(&MachineFrame::Command {
                command: MachineCommand::BackgroundCommand {
                    request_id: "bg".into(),
                    request: Box::new(request),
                },
            })
            .unwrap(),
        )
    };
    let reconcile = request(Command::Reconcile {
        expected_ids: vec![],
        include_all_manifests: true,
    });
    let reply = |id: &str, response| {
        Message::text(
            serde_json::to_string(&MachineFrame::Event {
                event: MachineEvent::BackgroundCommandResponse {
                    request_id: id.into(),
                    response: Box::new(response),
                },
            })
            .unwrap(),
        )
    };
    let empty = || Response::Reconciled {
        entries: vec![],
        all_manifests: vec![],
    };
    let mut record = Record::default();
    assert!(inspect(&reconcile, false, &mut record).is_err());
    record.negotiated_protocol = Some(BACKGROUND_COMMANDS_PROTOCOL_VERSION - 1);
    assert!(inspect(&reconcile, false, &mut record).is_err());
    record.negotiated_protocol = Some(BACKGROUND_COMMANDS_PROTOCOL_VERSION);
    assert!(inspect(&reconcile, true, &mut record).is_err());
    assert!(
        inspect(
            &request(Command::Reconcile {
                expected_ids: vec![],
                include_all_manifests: false,
            }),
            false,
            &mut record,
        )
        .is_err()
    );
    assert!(inspect(&reply("bg", empty()), true, &mut record).is_err());
    assert!(inspect(&reconcile, false, &mut record).unwrap().is_none());
    assert!(inspect(&reconcile, false, &mut record).is_err());
    assert!(inspect(&reply("bg", empty()), false, &mut record).is_err());
    assert!(inspect(&reply("other", empty()), true, &mut record).is_err());
    assert!(record.reply("bg").is_err());
    for (entries, all_manifests) in [(true, false), (false, true)] {
        let entry = || ReconcileEntry::NotFoundTombstoned {
            command_id: "bg-unexpected".into(),
        };
        let response = Response::Reconciled {
            entries: entries.then(entry).into_iter().collect(),
            all_manifests: all_manifests.then(entry).into_iter().collect(),
        };
        assert!(inspect(&reply("bg", response), true, &mut record).is_err());
    }
    assert!(
        inspect(
            &reply(
                "bg",
                Response::Refused {
                    code: "unexpected".into(),
                    message: "not an empty inventory".into(),
                }
            ),
            true,
            &mut record,
        )
        .is_err()
    );
    assert!(
        inspect(&reply("bg", empty()), true, &mut record)
            .unwrap()
            .is_none()
    );
    assert!(inspect(&reply("bg", empty()), true, &mut record).is_err());
    assert!(record.pending.is_empty());
    assert_eq!(record.counts.background_reconcile_requests, 1);
    assert_eq!(record.counts.background_reconcile_replies, 1);
    assert!(!record.configured);
    assert!(record.counts.commands.is_empty());
    assert_eq!(record.counts.replies, 0);

    record.command("code".into(), "coreFile").unwrap();
    assert!(inspect(&reply("code", empty()), true, &mut record).is_err());
    assert!(record.reply("code").unwrap().is_none());
    assert_eq!(record.counts.commands.get("coreFile"), Some(&1));
    assert_eq!(record.counts.replies, 1);
    assert!(record.reset_negotiation().is_ok());

    record.negotiated_protocol = Some(BACKGROUND_COMMANDS_PROTOCOL_VERSION);
    inspect(&reconcile, false, &mut record).unwrap();
    assert!(record.reset_negotiation().is_err());
    assert!(inspect(&reply("bg", empty()), true, &mut record).is_err());
}

#[test]
fn relay_capability_admission_never_admits_workload_rpcs() {
    use crate::machine_protocol::workflow;
    let mut record = Record {
        negotiated_protocol: Some(crate::machine_protocol::MACHINE_PROTOCOL_VERSION),
        ..Record::default()
    };
    for command in [
        MachineCommand::BackgroundCommand {
            request_id: "bg".into(),
            request: Box::new(background_command::Command::Reconcile {
                expected_ids: vec!["bg-unexpected".into()],
                include_all_manifests: true,
            }),
        },
        MachineCommand::BackgroundCommand {
            request_id: "bg".into(),
            request: Box::new(background_command::Command::Purge {
                command_id: "bg-unexpected".into(),
            }),
        },
        MachineCommand::Workflow {
            request_id: "wf".into(),
            request: Box::new(workflow::Command::Reconcile {
                expected_ids: vec![],
                include_all_manifests: true,
            }),
        },
    ] {
        let message =
            Message::text(serde_json::to_string(&MachineFrame::Command { command }).unwrap());
        assert!(inspect(&message, false, &mut record).is_err());
    }
    assert!(record.pending.is_empty());
    for event in [
        MachineEvent::BackgroundCommandResponse {
            request_id: "bg".into(),
            response: Box::new(background_command::Response::Reconciled {
                entries: vec![],
                all_manifests: vec![],
            }),
        },
        MachineEvent::WorkflowResponse {
            request_id: "wf".into(),
            response: Box::new(workflow::Response::Reconciled {
                entries: vec![],
                all_manifests: vec![],
            }),
        },
    ] {
        let message = Message::text(serde_json::to_string(&MachineFrame::Event { event }).unwrap());
        assert!(inspect(&message, true, &mut record).is_err());
    }
    assert!(record.pending.is_empty());
    assert!(record.counts.commands.is_empty());
    assert_eq!(record.counts.replies, 0);
}

#[test]
fn relay_accepts_only_scoped_uninstall_preflight_and_bounds_correlation() {
    let mut step = crate::machine_protocol::plugin_step::fixture();
    step.service_id = SERVICE.into();
    step.machine_id = MACHINE.into();
    step.plugin_id = "zed".into();
    let mut record = Record::default();
    command_frame(
        MachineCommand::QueryPluginUninstallStep {
            request_id: "preflight".into(),
            step: Box::new(step.clone()),
        },
        &mut record,
    )
    .unwrap();
    assert!(record.command("preflight".into(), "uninstallStep").is_err());
    assert!(record.reply("preflight").unwrap().is_none());
    step.machine_id = "another-machine".into();
    assert!(
        command_frame(
            MachineCommand::UninstallPluginStep {
                request_id: "wrong-target".into(),
                step: Box::new(step),
            },
            &mut record,
        )
        .is_err()
    );
    for index in 0..32 {
        record
            .command(index.to_string(), "readBufferLease")
            .unwrap();
    }
    assert!(
        record
            .command("overflow".into(), "readBufferLease")
            .is_err()
    );
}

#[test]
fn relay_core_pages_are_limited_to_the_named_fixture_and_never_raw_or_arbitrary_reads() {
    for (payload, accepted) in [
        (
            json!({"root":"/fixture", "type":"file", "path":read_routes::FILE, "cursor":null}),
            true,
        ),
        (
            json!({"root":"/fixture", "type":"file", "path":"other", "cursor":null}),
            false,
        ),
        (
            json!({"root":"/fixture", "type":"file_raw", "path":read_routes::FILE}),
            false,
        ),
        (
            json!({"root":"/fixture", "type":"directory", "path":"", "limit":20}),
            false,
        ),
    ] {
        let mut record = Record::default();
        let result = command_frame(
            MachineCommand::AdapterRequest {
                request_id: "core-file".into(),
                adapter: "code".into(),
                payload,
                workspace_incarnation: None,
            },
            &mut record,
        );
        assert_eq!(result.is_ok(), accepted);
        if accepted {
            assert_eq!(record.counts.commands.get("coreFile"), Some(&1));
            assert!(record.reply("core-file").unwrap().is_none());
        } else {
            assert!(record.pending.is_empty());
        }
    }
}

/// Only the named advertised-root reads may carry a Machine-owned identity.
#[test]
fn relay_root_identities_belong_only_to_the_separate_advertised_workspace() {
    let swap = format!("/fixture/{}", root_identity::ROOT);
    let colocated = format!("/fixture/{}", colocated::ROOT);
    for (root, path, incarnation, accepted) in [
        (
            swap.as_str(),
            root_identity::FILE,
            Some("0123456789abcdef0123456789abcdef"),
            true,
        ),
        // A pre-fix Controller carries nothing; the relay forwards that read
        // so the product check, not the relay, records the failure.
        (swap.as_str(), root_identity::FILE, None, true),
        (
            colocated.as_str(),
            colocated::FILE,
            Some("0123456789abcdef0123456789abcdef"),
            true,
        ),
        (colocated.as_str(), colocated::FILE, None, true),
        (colocated.as_str(), colocated::FILE, Some(""), false),
        (
            colocated.as_str(),
            "other.txt",
            Some("0123456789abcdef0123456789abcdef"),
            false,
        ),
        // The Session-route fixture must never borrow that identity.
        (
            "/fixture",
            read_routes::FILE,
            Some("0123456789abcdef0123456789abcdef"),
            false,
        ),
        // Structurally invalid carried values are refused outright.
        (swap.as_str(), root_identity::FILE, Some(""), false),
        (swap.as_str(), root_identity::FILE, Some("has-dash"), false),
        (
            swap.as_str(),
            root_identity::FILE,
            Some(&"a".repeat(129)),
            false,
        ),
        // The identified root serves only its own named fixture file.
        (
            swap.as_str(),
            "other.txt",
            Some("0123456789abcdef0123456789abcdef"),
            false,
        ),
    ] {
        let mut record = Record::default();
        let result = command_frame(
            MachineCommand::AdapterRequest {
                request_id: "swap-file".into(),
                adapter: "code".into(),
                payload: json!({"root":root, "type":"file", "path":path, "cursor":null}),
                workspace_incarnation: incarnation.map(str::to_owned),
            },
            &mut record,
        );
        assert_eq!(result.is_ok(), accepted, "{root} {path} {incarnation:?}");
        assert_eq!(
            record
                .counts
                .commands
                .get(if root == colocated {
                    "coreColocatedFile"
                } else {
                    "coreSwapFile"
                })
                .copied(),
            accepted.then_some(1)
        );
    }
}

#[test]
fn relay_language_reads_require_the_preopened_fixture_and_an_absolute_worktree() {
    for kind in language_reads::COMMANDS {
        for (path, root, accepted) in [
            (language_reads::FILE, "/fixture/workspace", true),
            ("other.txt", "/fixture/workspace", false),
            ("../fixture.txt", "/fixture/workspace", false),
            (language_reads::FILE, "relative/workspace", false),
            (language_reads::FILE, "/fixture/other", false),
        ] {
            let mut record = Record::default();
            let result = command_frame(
                MachineCommand::AdapterRequest {
                    request_id: "language-read".into(),
                    adapter: "zed".into(),
                    payload: json!({"type":kind, "path":path, "worktree":root}),
                    workspace_incarnation: None,
                },
                &mut record,
            );
            assert_eq!(result.is_ok(), accepted);
            if accepted {
                assert_eq!(record.counts.commands.get(kind), Some(&1));
                assert!(record.reply("language-read").unwrap().is_none());
            } else {
                assert!(record.pending.is_empty());
            }
        }
    }
}

#[test]
fn relay_refuses_path_reads_reload_and_unsolicited_replies() {
    for kind in [
        "openBuffer",
        "closeBuffer",
        "bufferHover",
        "reloadBuffers",
        "bufferLanguage",
        "prepareBufferSync",
        "bufferSync",
        "bufferNavigationSupport",
        "prepareBufferNavigation",
        "bufferNavigation",
        "prepareNavigationBuffer",
    ] {
        let command = MachineCommand::AdapterRequest {
            request_id: "id".into(),
            adapter: "zed".into(),
            payload: json!({"type":kind}),
            workspace_incarnation: None,
        };
        assert!(command_frame(command, &mut Record::default()).is_err());
    }
    assert!(Record::default().reply("unrequested").is_err());
    for protocol in [
        18,
        19,
        20,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION + 1,
    ] {
        assert!(
            handshake(
                MachineFrame::Welcome {
                    protocol,
                    controller_epoch: 1,
                    heartbeat_interval_ms: 1000,
                    desired_components: vec![]
                },
                false,
                &mut Record::default()
            )
            .is_err()
        );
    }
    // Supported negotiations reach the product checks; only the receipt
    // decides which one may be accepted.
    for protocol in 21..=crate::machine_protocol::MACHINE_PROTOCOL_VERSION {
        let mut record = Record::default();
        handshake(
            MachineFrame::Welcome {
                protocol,
                controller_epoch: 1,
                heartbeat_interval_ms: 1000,
                desired_components: vec![],
            },
            false,
            &mut record,
        )
        .unwrap();
        assert_eq!(record.counts.protocols, vec![protocol]);
    }
}

#[test]
fn relay_synchronization_is_closed_site_bound_and_never_generic_forwarding() {
    use crate::machine_protocol::code_buffer_sync::{Action, BufferRef, Content, Purpose, Request};
    let mut request = Request {
        service_id: SERVICE.into(),
        machine_id: MACHINE.into(),
        action: Action::Prepare {
            lease: BufferRef {
                instance: "a".repeat(32),
                id: "0000000000000001".into(),
            },
            purpose: Purpose::RefreshFromDisk,
            content: Content {
                sha256: "b".repeat(64),
                utf8_bytes: 1,
            },
        },
    };
    let mut record = Record::default();
    command_frame(
        MachineCommand::CodeBufferSync {
            request_id: "owned-sync".into(),
            request: Box::new(request.clone()),
        },
        &mut record,
    )
    .unwrap();
    assert_eq!(record.counts.commands.get("codeSyncPrepare"), Some(&1));
    assert!(record.reply("owned-sync").unwrap().is_none());
    request.machine_id = "other".into();
    assert!(
        command_frame(
            MachineCommand::CodeBufferSync {
                request_id: "wrong-machine".into(),
                request: Box::new(request),
            },
            &mut record
        )
        .is_err()
    );
    assert!(record.pending.is_empty());
}
