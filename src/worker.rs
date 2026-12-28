//! Detached per-session ACP worker.
//!
//! A worker owns exactly one ACP client connection and its adapter subtree. It
//! connects *out* to Machine broker, so Cowboy and Machine broker may restart while the worker
//! keeps an in-flight prompt and pending permission responders alive.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_client_protocol::v1::schema::ContentBlock;
use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use crate::acp::{self, AgentCommand};
use crate::agent_model::{Event, Status};
use crate::agent_sink::AgentSink;
use crate::provider;
use crate::runtime_wire::{
    Frame, FrameReader, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, PeerRole, RuntimeEvent,
    WorkerCommand, WorkerSnapshot, WorkerState, read_frame, write_frame,
};

const BROKER_RECONNECT_INITIAL_DELAY: Duration = Duration::from_millis(100);
mod crashed_drain;
mod execution_launch;
mod mcp_launch;
mod remote_sink;
mod request_observation;
mod sandbox_extensions;
pub mod startup_gate;
mod task_controls;
mod workspace;
pub use remote_sink::RemoteSink;
use workspace::{WorkspaceIdentity, workspace_identity};
const BROKER_RECONNECT_MAX_DELAY: Duration = Duration::from_secs(5);
const BROKER_CONNECTION_STABLE_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkerArgs {
    #[serde(skip)]
    pub launch_scope: Option<startup_gate::WorkerLaunchScopeV1>,
    pub mcp_plan: Option<Box<crate::mcp_binding::NativeLaunchPlan>>,
    pub socket: PathBuf,
    pub session_id: String,
    pub provider: String,
    pub provider_version: String,
    pub provider_generation_digest: String,
    pub provider_auth_generation: Option<u64>,
    pub provider_credential_auth_generation: Option<u64>,
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    pub cwd: PathBuf,
    pub resume: Option<String>,
    /// First native thread forks this source instead of `session/new`.
    pub native_fork: Option<crate::runtime_wire::NativeFork>,
    pub system: bool,
    pub generation: String,
    pub worker_epoch: Option<String>,
    pub fallback_for: Option<String>,
    pub execution_binding: Option<crate::execution_environment::ExecutionBinding>,
    pub subagent_policy: Option<crate::runtime_wire::SubagentLaunchPolicy>,
    pub swarm_policy: Option<crate::runtime_wire::SwarmLaunchPolicy>,
    pub workflow_agent_policy: Option<crate::runtime_wire::WorkflowAgentLaunchPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_launch: Option<crate::runtime_wire::DelegationLaunchSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_config_preferences: Option<serde_json::Map<String, serde_json::Value>>,
}

pub(super) struct PendingTurnSettlement {
    pub(super) id: u64,
    pub(super) done_rx: tokio::sync::watch::Receiver<bool>,
    pub(super) deferred_status: Option<(WorkerState, Option<String>)>,
}

pub struct Shared {
    btw: tokio::sync::broadcast::Sender<Frame>,
    session_id: String,
    worker_epoch: String,
    generation: String,
    executable: Option<String>,
    fallback_for: Option<String>,
    system: bool,
    next_seq: AtomicU64,
    snapshot: Mutex<WorkerSnapshot>,
    outbox: Mutex<BTreeMap<u64, RuntimeEvent>>,
    pub trace_outbox: Mutex<BTreeMap<u64, Vec<crate::runtime_trace::SpanRecord>>>,
    telemetry: Mutex<crate::worker_telemetry::WorkerTelemetry>,
    request_observer: Option<request_observation::Observer>,
    notify: mpsc::UnboundedSender<()>,
    seen_commands: Mutex<HashSet<String>>,
    /// In-flight `(cmid, command_id)` pairs for prompts handed to the ACP
    /// thread, so `RemoteSink::requeue_prompt` emits the original `command_id`
    /// on `UndeliveredPrompt` rather than a placeholder.
    prompt_commands: Mutex<VecDeque<(Option<String>, String)>>,
    /// Accepted prompt command ids handed to ACP that have not yet emitted
    /// `TurnStarted`, `UndeliveredPrompt`, or pre-start retirement. Reflected
    /// in `snapshot.pending_prompt_count` before ACKing so broker snapshots
    /// prove ownership across an immediate Controller restart (R4-#3).
    /// Always acquired after `snapshot`.
    accepted_unstarted_prompts: Mutex<HashSet<String>>,
    /// Set whenever local pre-start prompt retirement changes `pending_prompt_count`
    /// without an immediate `Frame::Snapshot` in `process_broker_command` so
    /// `send_outbox` publishes an authoritative sequenced snapshot (R5-M8).
    pending_snapshot_dirty: AtomicBool,
    /// Completion signal and deferred post-turn terminal status for the most
    /// recent turn whose async execution-ledger settlement is still emitting
    /// `TurnEnded` (R4-#4, R5-H3).
    pending_turn_settlement: Mutex<Option<PendingTurnSettlement>>,
    settlement_seq: AtomicU64,
    /// Digests of prompt images Cowboy stored before dispatch, newest last.
    /// Their echoes travel by reference instead of carrying the bytes back.
    echo_artifacts: Mutex<VecDeque<String>>,
    workspace_path: PathBuf,
    workspace_identity: Option<WorkspaceIdentity>,
    execution: Option<Arc<crate::worker_execution::Client>>,
    /// A remote managed child's round, read once from its execution target
    /// before the first prompt; each round starts a new worker.
    managed_round: Option<ManagedRound>,
    /// Options the signed package's presets set; see `PreparedLaunch`.
    preset_options: std::collections::BTreeSet<String>,
    /// Passive observation of subagents' own updates.
    observation: Observation,
    /// Raw verified live P2 wrap-up capability observed on ACP initialize.
    raw_wrap_up_steering: AtomicBool,
    /// Single-slot O(1) coalesced wrap-up hint handoff to `src/acp.rs`.
    wrap_up_hint: Arc<crate::acp_wrap_up::WrapUpHintSlot>,
    /// Cooperative crashed-worker drain and native-cycle tracking state.
    crashed_drain: crashed_drain::State,
}

/// Passive observation of subagents' own updates (docs/subagents.md).
#[derive(Default)]
struct Observation {
    /// The latest prompt's Controller keeps observed subagent transcripts.
    enabled: AtomicBool,
    /// Runtime protocol negotiated with the Machine broker; observations are
    /// retired at egress below `SUBAGENT_OBSERVATION_PROTOCOL_VERSION`.
    peer_protocol: AtomicU16,
    /// Per child, observed updates dropped since its last emitted one. Only
    /// the ACP thread touches it.
    dropped: Mutex<HashMap<String, u64>>,
}

/// Unacknowledged runtime events beyond which a subagent's observed update is
/// dropped instead of queued: observation never grows the outbox without
/// bound while the Controller is away, and never waits for it.
const OBSERVE_OUTBOX_LIMIT: usize = 4096;
/// Serialized bytes one observed update may carry, far below a frame.
const OBSERVE_MAX_BYTES: usize = 1024 * 1024;
/// Children whose dropped updates are attributed; more are not counted.
const OBSERVE_DROP_CHILDREN: usize = 1024;

struct ManagedRound {
    ready: tokio::sync::watch::Receiver<Option<Result<(), String>>>,
    marker: Arc<Mutex<Option<crate::managed_calls::round::RoundMarker>>>,
}

fn current_executable() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|path| path.display().to_string())
}

fn snapshot_is_managed_read_only(snapshot: &WorkerSnapshot) -> bool {
    snapshot
        .launch
        .as_ref()
        .and_then(|launch| launch.execution_binding.as_ref())
        .and_then(crate::execution_environment::ExecutionBinding::managed)
        .is_some()
}

impl Shared {
    fn managed_read_only(&self) -> bool {
        snapshot_is_managed_read_only(&self.snapshot.lock())
    }

    fn emit(&self, event: RuntimeEvent) -> u64 {
        // Keep sequence assignment, drain suppression, and event/metadata
        // admission totally ordered under `outbox` -> `snapshot`.
        let mut outbox = self.outbox.lock();
        if crashed_drain::should_suppress_event_locked(self, &event) {
            return self.snapshot.lock().last_runtime_seq;
        }
        self.emit_locked(&mut outbox, event)
    }
    fn emit_locked(&self, outbox: &mut BTreeMap<u64, RuntimeEvent>, event: RuntimeEvent) -> u64 {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        request_observation::heartbeat::boundary(self, &event);
        self.apply_snapshot_event(seq, &event);
        let diagnostics = self.telemetry.lock().event(&event);
        crate::logs::runtime_spans(&self.session_id, &diagnostics);
        if crate::logs::forward_runtime() && !diagnostics.is_empty() {
            let mut traces = self.trace_outbox.lock();
            if traces.len() < 128 {
                traces.insert(seq, diagnostics);
            }
        }
        outbox.insert(seq, event);
        let _ = self.notify.send(());
        seq
    }

    fn apply_snapshot_event(&self, seq: u64, event: &RuntimeEvent) {
        let mut snapshot = self.snapshot.lock();
        snapshot.last_runtime_seq = seq;
        snapshot.observe_native_thread(event);
        match event {
            RuntimeEvent::Ready { .. } => {
                snapshot.state = WorkerState::Running;
                snapshot.exit_detail = None;
                self.readiness_window(false);
            }
            RuntimeEvent::Status { state, detail } => {
                crashed_drain::apply_status_to_snapshot(self, &mut snapshot, *state, detail);
                if *state == WorkerState::Exited {
                    snapshot.pending_permissions.clear();
                }
            }
            RuntimeEvent::PermissionRequest { request_id, .. } => {
                if !snapshot.pending_permissions.contains(request_id) {
                    snapshot.pending_permissions.push(request_id.clone());
                }
            }
            RuntimeEvent::PermissionResolved { request_id, .. } => {
                snapshot.pending_permissions.retain(|id| id != request_id);
            }
            RuntimeEvent::TurnStarted {
                turn_id,
                command_id,
            } => {
                if let Some(ledger) = self.execution.as_ref().and_then(|client| client.ledger()) {
                    ledger.begin_turn(turn_id);
                }
                self.retire_accepted_unstarted_locked(&mut snapshot, command_id);
                snapshot.current_turn_id = Some(turn_id.clone());
                // A Cowboy turn owns delivery from here; the adapter ends the
                // self-started cycle when it receives the prompt.
                snapshot.native_cycle_id = None;
                snapshot.state = WorkerState::Busy;
                snapshot.exit_detail = None;
            }
            RuntimeEvent::TurnEnded { turn_id, .. } => {
                if snapshot.current_turn_id.as_deref() == Some(turn_id) {
                    snapshot.current_turn_id = None;
                    // An asynchronous question need not have a resolution event.
                    // Retire it before publishing a possible crash or reconnect.
                    snapshot.pending_permissions.clear();
                }
            }
            RuntimeEvent::ConfigOptions { options } => {
                snapshot.config_options = Some(options.clone());
            }
            RuntimeEvent::ContextUsage { used, size, .. } => {
                snapshot.context_used = Some(*used);
                snapshot.context_size = Some(*size);
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::current_turn_support(update).is_some() =>
            {
                snapshot.supports_current_turn =
                    crate::runtime_wire::current_turn_support(update).unwrap_or(false);
                snapshot.delivery_controls.next_checkpoint = update
                    .get("nextCheckpoint")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if let Some(raw_wrap_up) = crate::runtime_wire::wrap_up_steering_support(update) {
                    self.raw_wrap_up_steering.store(
                        raw_wrap_up && self.raw_wrap_up_launch_eligible_inner(&snapshot),
                        Ordering::Relaxed,
                    );
                }
                self.apply_effective_wrap_up(&mut snapshot);
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::background_tasks_count(update).is_some() =>
            {
                snapshot.apply_background_tasks_update(update);
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::uncertain_effect(update).is_some() =>
            {
                if let Some(effect) = crate::runtime_wire::uncertain_effect(update) {
                    crate::runtime_wire::merge_uncertain_effect(
                        &mut snapshot.uncertain_effect,
                        effect,
                    );
                }
            }
            RuntimeEvent::Update { update, .. }
                if crate::runtime_wire::native_cycle(update).is_some() =>
            {
                let cycle = crate::runtime_wire::native_cycle(update).flatten();
                let active = cycle.is_some();
                self.crashed_drain
                    .native_cycle_active
                    .store(active, Ordering::Release);
                snapshot.native_cycle_active = active;
                snapshot.native_cycle_id = cycle;
            }
            RuntimeEvent::UndeliveredPrompt { command_id, .. } => {
                self.retire_accepted_unstarted_locked(&mut snapshot, command_id);
            }
            RuntimeEvent::AgentSessionId { .. }
            | RuntimeEvent::Update { .. }
            | RuntimeEvent::ScheduleWakeup { .. }
            | RuntimeEvent::CommandRejected { .. }
            | RuntimeEvent::Error { .. } => {}
        }
    }

    pub fn snapshot(&self) -> WorkerSnapshot {
        self.snapshot.lock().clone()
    }

    pub(super) fn raw_wrap_up_launch_eligible_inner(&self, snapshot: &WorkerSnapshot) -> bool {
        !snapshot_is_managed_read_only(snapshot)
            && snapshot.launch.as_ref().is_some_and(|launch| {
                crate::wrap_up::is_antigravity_provider(&launch.provider)
                    && crate::wrap_up::semver_at_least(
                        &launch.provider_version,
                        crate::wrap_up::ANTIGRAVITY_WRAP_UP_MIN_PROVIDER_VERSION,
                    )
                    && !launch.provider_generation_digest.trim().is_empty()
            })
    }

    pub(super) fn raw_wrap_up_launch_eligible(&self) -> bool {
        let snapshot = self.snapshot.lock();
        self.raw_wrap_up_launch_eligible_inner(&snapshot)
    }

    pub(super) fn raw_native_steering_launch_eligible_inner(
        &self,
        snapshot: &WorkerSnapshot,
    ) -> bool {
        !snapshot_is_managed_read_only(snapshot)
            && snapshot.launch.as_ref().is_some_and(|launch| {
                crate::wrap_up::is_antigravity_provider(&launch.provider)
                    && crate::wrap_up::semver_at_least(
                        &launch.provider_version,
                        crate::wrap_up::ANTIGRAVITY_NATIVE_STEERING_MIN_PROVIDER_VERSION,
                    )
                    && !launch.provider_generation_digest.trim().is_empty()
            })
    }

    pub(super) fn raw_native_steering_launch_eligible(&self) -> bool {
        let snapshot = self.snapshot.lock();
        self.raw_native_steering_launch_eligible_inner(&snapshot)
    }

    fn apply_effective_wrap_up(&self, snapshot: &mut WorkerSnapshot) {
        let provider = snapshot
            .launch
            .as_ref()
            .map(|launch| launch.provider.as_str());
        let provider_version = snapshot
            .launch
            .as_ref()
            .filter(|launch| !launch.provider_generation_digest.trim().is_empty())
            .map(|launch| launch.provider_version.as_str());
        crate::wrap_up::clamp_delivery_capabilities_for_provider_version(
            provider,
            provider_version,
            &mut snapshot.supports_current_turn,
            &mut snapshot.delivery_controls.next_checkpoint,
        );
        let peer_protocol = self.observation.peer_protocol.load(Ordering::Relaxed);
        snapshot.wrap_up_steering = self.raw_wrap_up_steering.load(Ordering::Relaxed)
            && self.raw_wrap_up_launch_eligible_inner(snapshot)
            && peer_protocol >= crate::runtime_wire::WRAP_UP_STEERING_RUNTIME_PROTOCOL_VERSION;
    }

    fn recompute_wrap_up_steering(&self) {
        let mut snapshot = self.snapshot.lock();
        self.apply_effective_wrap_up(&mut snapshot);
    }

    /// Hand `command` to the ACP thread. A cancellation fences the current
    /// turn's target process starts as the agent is asked to stop.
    fn forward(&self, tx: &mpsc::UnboundedSender<AgentCommand>, command: AgentCommand) -> bool {
        if matches!(
            command,
            AgentCommand::Cancel | AgentCommand::CancelTurn { .. }
        ) && let Some(execution) = &self.execution
        {
            execution.cancel_turn();
        }
        tx.send(command).is_ok()
    }

    /// Surface a lost mutation reply: the session holds an effect whose
    /// outcome on the target is unknown until the owner reviews it.
    fn mark_uncertain_effect(&self, method: &str, sequence: u64) {
        let _commit = self.crashed_drain.drain_commit_lock.lock();
        if self.crashed_drain.drain_committed() {
            return;
        }
        let effect = crate::runtime_wire::UncertainEffect {
            method: method.to_owned(),
            sequence,
        };
        crate::runtime_wire::merge_uncertain_effect(
            &mut self.snapshot.lock().uncertain_effect,
            effect.clone(),
        );
        // Published to the broker and Controller at once, ahead of the turn's
        // completion, not only in the next handshake's snapshot.
        self.emit(RuntimeEvent::Update {
            update: crate::runtime_wire::uncertain_effect_update(&effect),
            cmid: None,
        });
        self.emit(RuntimeEvent::Error {
            message: format!("The outcome of a target {method} is unknown (its reply was lost); review the workspace before continuing"),
        });
    }

    pub fn ack(&self, seq: u64) {
        self.outbox.lock().retain(|candidate, _| *candidate > seq);
        self.trace_outbox
            .lock()
            .retain(|candidate, _| *candidate > seq);
    }

    fn mark_command(&self, command_id: &str) -> bool {
        self.seen_commands.lock().insert(command_id.to_owned())
    }

    fn unmark_command(&self, command_id: &str) {
        self.seen_commands.lock().remove(command_id);
    }

    fn remember_echo_artifacts(&self, content: &[serde_json::Value]) {
        const RETAINED: usize = 32;
        let digests = content.iter().filter_map(|block| {
            (block.get("type").and_then(serde_json::Value::as_str) == Some("image"))
                .then(|| block.get("data").and_then(serde_json::Value::as_str))
                .flatten()
                .and_then(crate::artifacts::large_image_digest)
        });
        let mut stored = self.echo_artifacts.lock();
        for digest in digests {
            if !stored.contains(&digest) {
                stored.push_back(digest);
            }
        }
        while stored.len() > RETAINED {
            stored.pop_front();
        }
    }
}

fn generated_epoch() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    format!("{}-{now}", std::process::id())
}

/// Runs `worker` until it ends or the process receives SIGTERM. A Machine
/// hibernates an idle systemd worker by stopping its unit; returning here
/// lets the caller's log guard flush queued evidence and record a clean stop
/// within the unit's stop timeout, where the default action lost both. The
/// unit's control group ends the Provider processes.
/// The handler is installed before this returns, so a signal that arrives
/// before the first poll is not lost.
pub fn until_terminated(
    session: String,
    worker: impl std::future::Future<Output = Result<()>>,
) -> Result<impl std::future::Future<Output = Result<()>>> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            result = worker => result,
            _ = terminate.recv() => {
                tracing::info!(event_name = signal_codes::SignalCode::CowboyWorkerTerminated.as_str(), %session, "worker stopped by SIGTERM");
                Ok(())
            }
        }
    })
}

/// Run a detached worker until natural completion or SIGTERM, giving the ACP
/// thread a bounded settlement window so execution processes are terminated
/// or durably parked before exit.
pub async fn run_until_terminated(args: WorkerArgs) -> Result<()> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let (sigterm_tx, sigterm_rx) = tokio::sync::oneshot::channel::<()>();
    let ledger_slot: Arc<Mutex<Option<Arc<crate::worker_execution::Ledger>>>> = Arc::default();
    let session = args.session_id.clone();
    let worker = run_with_shutdown(args, Some(sigterm_rx), Some(Arc::clone(&ledger_slot)));
    tokio::pin!(worker);
    tokio::select! {
        result = &mut worker => result,
        _ = terminate.recv() => {
            tracing::info!(event_name = signal_codes::SignalCode::CowboyWorkerTerminated.as_str(), %session, "worker received SIGTERM; settling execution ledger");
            let _ = sigterm_tx.send(());
            let result = match tokio::time::timeout(Duration::from_secs(13), &mut worker).await {
                Ok(result) => result,
                Err(_) => {
                    tracing::warn!(event_name = signal_codes::SignalCode::CowboyWorkerTerminatedTimeout.as_str(), %session, "worker SIGTERM settlement bound reached; durable ledger retains remaining obligations");
                    Ok(())
                }
            };
            // Finalize unresolved effects on EVERY exit path after SIGTERM
            // (including broker rejection errors before deadline). No-op when clean.
            if let Some(ledger) = ledger_slot.lock().clone() {
                ledger.mark_unresolved_effects_uncertain();
            }
            result
        }
    }
}

/// Run one detached worker until its ACP session and acknowledged outbox have
/// both drained.
pub async fn run(args: WorkerArgs) -> Result<()> {
    run_with_shutdown(args, None, None).await
}

struct PreparedWorkerLaunch {
    prepared: provider::PreparedLaunch,
    spec: provider::LaunchSpec,
    _mcp_descriptor: Option<tempfile::NamedTempFile>,
    managed_child: bool,
    epoch: String,
    executable: Option<String>,
    launch: crate::runtime_wire::StartSession,
}

async fn prepare_worker_launch(args: &WorkerArgs) -> Result<PreparedWorkerLaunch> {
    let managed_child = args
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.managed_child());
    let automation_run = execution_launch::validate_automation_run_binding(args)?;
    if let Some(child) = &managed_child {
        anyhow::ensure!(
            child.session_id == args.session_id && std::path::Path::new(&child.cwd) == args.cwd,
            "managed child worker identity mismatch"
        );
    }
    let remote_managed = args
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.decode().ok())
        .filter(|binding| binding.managed.is_some());
    if let Some(binding) = &remote_managed {
        anyhow::ensure!(
            binding.workspace.worktree_id == args.session_id,
            "managed child worker identity mismatch"
        );
    }
    let managed_profile = args
        .execution_binding
        .as_ref()
        .and_then(crate::execution_environment::ExecutionBinding::managed)
        .map(|managed| managed.profile);
    let delegation = args.delegation_launch.as_ref();
    if let Some(delegation) = delegation {
        anyhow::ensure!(
            automation_run.is_none() && managed_profile.is_none(),
            "delegation cannot be combined with a managed or automation launch"
        );
        anyhow::ensure!(
            delegation.codex.is_none() || args.provider == "codex",
            "Codex delegation configuration requires the codex Provider"
        );
    }
    let (prepared, selected_behavior) =
        execution_launch::prepare_provider(args, automation_run.as_ref(), managed_profile).await?;
    let mut spec = prepared.spec.clone();
    if let Some(delegation) = delegation {
        execution_launch::apply_delegation_config(&mut spec, delegation.codex.as_ref())?;
    }
    let _mcp_descriptor = mcp_launch::configure(args, &prepared, &mut spec)?;
    let provider_behavior = selected_behavior.or_else(|| {
        (!args.provider_generation_digest.is_empty())
            .then(|| crate::provider::behavior(&args.provider))
    });
    let configuration = provider_behavior.as_ref().map_or_else(
        || crate::provider::legacy_behavior(&args.provider).configuration,
        |behavior| behavior.configuration.clone(),
    );
    let context_budget = std::env::var(crate::deepseek_context::SESSION_CONTEXT_WINDOW_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .zip(
            std::env::var(crate::deepseek_context::SESSION_AUTO_COMPACT_TOKEN_LIMIT_ENV)
                .ok()
                .and_then(|value| value.parse::<u64>().ok()),
        )
        .and_then(|(window, compact)| {
            crate::deepseek_context::from_launch_values(&configuration, window, compact)
        });
    let cache_protection = std::env::var(crate::deepseek_cache::SESSION_POLICY_ENV)
        .ok()
        .and_then(|value| match value.as_str() {
            "auto" => Some(true),
            "off" => Some(false),
            _ => None,
        })
        .filter(|_| crate::deepseek_cache::supported_behavior(&configuration));
    let epoch = args.worker_epoch.clone().unwrap_or_else(generated_epoch);
    let executable = current_executable();
    let launch = execution_launch::worker_launch_declaration(
        args,
        provider_behavior,
        context_budget,
        cache_protection,
    );
    Ok(PreparedWorkerLaunch {
        prepared,
        spec,
        _mcp_descriptor,
        managed_child: managed_child.is_some(),
        epoch,
        executable,
        launch,
    })
}

async fn run_with_shutdown(
    args: WorkerArgs,
    sigterm_rx: Option<tokio::sync::oneshot::Receiver<()>>,
    ledger_slot: Option<Arc<Mutex<Option<Arc<crate::worker_execution::Ledger>>>>>,
) -> Result<()> {
    // The detached worker has its own process and never enters Cli::run.
    // Reqwest's provider-neutral TLS feature also needs this before a plain
    // loopback sidecar Client is constructed during Provider preparation.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let PreparedWorkerLaunch {
        prepared,
        mut spec,
        _mcp_descriptor,
        managed_child,
        epoch,
        executable,
        launch,
    } = prepare_worker_launch(&args).await?;
    let (notify_tx, notify_rx) = mpsc::unbounded_channel();
    let (endpoint, managed_round) = execution_launch::prepare(
        &args,
        &launch,
        &prepared,
        managed_child,
        &epoch,
        &notify_tx,
        &mut spec,
    )
    .await?;
    let expected_workspace_identity = workspace_identity(&args.cwd);
    let collector =
        request_observation::Collector::start(&mut spec, &args, &prepared, &epoch).await;
    let shared = Arc::new(Shared {
        btw: tokio::sync::broadcast::channel(256).0,
        session_id: args.session_id.clone(),
        worker_epoch: epoch.clone(),
        generation: args.generation.clone(),
        executable: executable.clone(),
        fallback_for: args.fallback_for,
        system: args.system,
        next_seq: AtomicU64::new(1),
        snapshot: Mutex::new(crashed_drain::initial_snapshot(
            args.session_id.clone(),
            epoch,
            args.generation,
            executable,
            launch,
        )),
        outbox: Mutex::new(BTreeMap::new()),
        trace_outbox: Mutex::default(),
        telemetry: Mutex::default(),
        request_observer: collector
            .as_ref()
            .map(|collector| collector.observer.clone()),
        notify: notify_tx,
        seen_commands: Mutex::new(HashSet::new()),
        prompt_commands: Mutex::new(VecDeque::new()),
        accepted_unstarted_prompts: Mutex::new(HashSet::new()),
        pending_snapshot_dirty: AtomicBool::new(false),
        pending_turn_settlement: Mutex::new(None),
        settlement_seq: AtomicU64::new(0),
        echo_artifacts: Mutex::new(VecDeque::new()),
        workspace_path: args.cwd.clone(),
        workspace_identity: expected_workspace_identity,
        execution: endpoint
            .as_ref()
            .map(|endpoint| Arc::clone(&endpoint.client)),
        managed_round,
        preset_options: prepared.preset_options.clone(),
        observation: Observation::default(),
        raw_wrap_up_steering: AtomicBool::new(false),
        wrap_up_hint: Arc::new(crate::acp_wrap_up::WrapUpHintSlot::new()),
        crashed_drain: crashed_drain::State::default(),
    });
    execution_launch::observe_with_slot(&shared, ledger_slot);
    request_observation::heartbeat::attach(&shared);
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (done_tx, mut done_rx) = mpsc::channel(1);
    let thread_shared = Arc::clone(&shared);
    let session_id = args.session_id.clone();
    let cwd = args.cwd;
    let start = match (args.resume, args.native_fork) {
        (Some(resume), _) => acp::NativeStart::Resume(resume),
        (None, Some(fork)) => acp::NativeStart::Fork(fork),
        (None, None) => acp::NativeStart::New,
    };
    let service_auth_projected = args.provider_auth_generation.is_some();
    let runtime = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name(format!("acp-worker-{session_id}"))
        .spawn(move || {
            let sink: Arc<dyn AgentSink> = Arc::new(RemoteSink {
                shared: Arc::clone(&thread_shared),
            });
            let settled_cleanly = acp::run_agent_with_stop(
                &spec,
                &session_id,
                cwd,
                start,
                service_auth_projected,
                args.initial_config_preferences,
                cmd_rx,
                &sink,
                &thread_shared.crashed_drain.terminal_stop,
            );
            // Unit loss and teardown end every recorded target process
            // while the Machine connection still carries the requests.
            if let Some(execution) = thread_shared.execution.clone() {
                runtime.block_on(execution_launch::settle(execution));
            }
            let _ = done_tx.blocking_send(settled_cleanly);
        })
        .context("spawning ACP worker thread")?;

    let result = connection_loop(
        &args.socket,
        shared,
        cmd_tx,
        notify_rx,
        &mut done_rx,
        sigterm_rx,
    )
    .await;
    // Keep exact session sidecars alive through ACP shutdown and outbox drain.
    // Dropping their kill-on-drop handles then tears down the full Provider
    // process tree before the worker exits.
    drop(prepared.sidecars);
    drop(endpoint);
    result
}

async fn connection_loop(
    socket: &PathBuf,
    shared: Arc<Shared>,
    cmd_tx: mpsc::UnboundedSender<AgentCommand>,
    mut notify_rx: mpsc::UnboundedReceiver<()>,
    done_rx: &mut mpsc::Receiver<bool>,
    mut sigterm_rx: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<()> {
    let mut backoff = BROKER_RECONNECT_INITIAL_DELAY;
    let mut cmd_tx = Some(cmd_tx);
    let mut shutdown_deadline: Option<tokio::time::Instant> = None;
    loop {
        if shutdown_deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            execution_launch::finalize_sigterm_cutoff(&shared);
            return Ok(());
        }
        let stream = match UnixStream::connect(socket).await {
            Ok(stream) => stream,
            Err(error) => {
                tracing::warn!(
                    reason = crate::logs::error_reason(&error),
                    error = %error,
                    socket = %socket.display(),
                    retry_after_ms = backoff.as_millis(),
                    "Machine broker unavailable; worker keeps running"
                );
                if wait_for_retry_or_sigterm(
                    &mut backoff,
                    &shared,
                    &mut cmd_tx,
                    &mut sigterm_rx,
                    &mut shutdown_deadline,
                )
                .await
                {
                    return Ok(());
                }
                continue;
            }
        };
        let connected_at = Instant::now();
        let outcome = connected(
            stream,
            Arc::clone(&shared),
            &mut cmd_tx,
            &mut notify_rx,
            done_rx,
            &mut sigterm_rx,
            &mut shutdown_deadline,
        )
        .await;
        if connected_at.elapsed() >= BROKER_CONNECTION_STABLE_AFTER {
            backoff = BROKER_RECONNECT_INITIAL_DELAY;
        }
        match outcome {
            Ok(ConnectedExit::WorkerDrained) => return Ok(()),
            Ok(ConnectedExit::Rejected { reason }) => {
                anyhow::bail!("Machine broker rejected worker: {reason}")
            }
            Ok(ConnectedExit::Disconnected) => {
                tracing::warn!(
                    reason = "broker_closed",
                    retry_after_ms = backoff.as_millis(),
                    "Machine broker connection closed; reconnecting"
                );
            }
            Err(error) => {
                tracing::warn!(
                    reason = crate::logs::failure_reason(&error),
                    error = %error,
                    retry_after_ms = backoff.as_millis(),
                    "Machine broker connection lost; reconnecting"
                );
            }
        }
        if wait_for_retry_or_sigterm(
            &mut backoff,
            &shared,
            &mut cmd_tx,
            &mut sigterm_rx,
            &mut shutdown_deadline,
        )
        .await
        {
            return Ok(());
        }
    }
}

async fn wait_for_retry_or_sigterm(
    backoff: &mut Duration,
    shared: &Arc<Shared>,
    cmd_tx: &mut Option<mpsc::UnboundedSender<AgentCommand>>,
    sigterm_rx: &mut Option<tokio::sync::oneshot::Receiver<()>>,
    shutdown_deadline: &mut Option<tokio::time::Instant>,
) -> bool {
    let sleep = tokio::time::sleep(*backoff);
    tokio::pin!(sleep);
    let expired = tokio::select! {
        () = &mut sleep => {
            *backoff = (*backoff * 2).min(BROKER_RECONNECT_MAX_DELAY);
            shutdown_deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
        }
        _ = async {
            if let Some(rx) = sigterm_rx.as_mut() {
                let _ = rx.await;
            }
        }, if sigterm_rx.is_some() => {
            *sigterm_rx = None;
            execution_launch::trigger_sigterm_settlement(shared, cmd_tx, shutdown_deadline);
            false
        }
        () = async {
            if let Some(deadline) = *shutdown_deadline {
                tokio::time::sleep_until(deadline).await;
            }
        }, if shutdown_deadline.is_some() => true,
    };
    if expired {
        execution_launch::finalize_sigterm_cutoff(shared);
    }
    expired
}

enum ConnectedExit {
    Disconnected,
    WorkerDrained,
    Rejected { reason: String },
}

async fn handshake_broker(
    shared: &Shared,
    reader: &mut tokio::net::unix::OwnedReadHalf,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
) -> Result<Option<ConnectedExit>> {
    let minimum_protocol = shared.snapshot.lock().launch.as_ref().map_or(
        if shared.execution.is_some() {
            2
        } else {
            MIN_PROTOCOL_VERSION
        },
        crate::runtime_wire::StartSession::minimum_protocol,
    );
    write_frame(
        writer,
        &Frame::Hello {
            role: PeerRole::Worker,
            min_protocol: minimum_protocol,
            max_protocol: PROTOCOL_VERSION,
            build: env!("CARGO_PKG_VERSION").to_owned(),
            session_id: Some(shared.session_id.clone()),
            worker_epoch: Some(shared.worker_epoch.clone()),
            generation: Some(shared.generation.clone()),
            executable: shared.executable.clone(),
            fallback_for: shared.fallback_for.clone(),
            outer_machine_protocol: None,
            post_edit_http: false,
            accepted_crashed_drain: shared.crashed_drain.active_drain_command_id(),
            reports_worker_pins: true,
        },
    )
    .await?;
    match read_frame(reader).await? {
        Some(Frame::Welcome { protocol, .. }) => {
            anyhow::ensure!(
                (minimum_protocol..=PROTOCOL_VERSION).contains(&protocol),
                "Machine broker selected an unsupported runtime protocol"
            );
            shared
                .observation
                .peer_protocol
                .store(protocol, Ordering::Relaxed);
            shared.recompute_wrap_up_steering();
        }
        Some(Frame::Reject { reason }) => return Ok(Some(ConnectedExit::Rejected { reason })),
        Some(other) => anyhow::bail!("unexpected Machine broker handshake frame: {other:?}"),
        None => return Ok(Some(ConnectedExit::Disconnected)),
    }
    write_frame(
        writer,
        &Frame::Snapshot {
            worker: Box::new(shared.snapshot()),
        },
    )
    .await?;
    crashed_drain::send_post_handshake_state(shared, writer).await?;
    Ok(None)
}

async fn connected(
    stream: UnixStream,
    shared: Arc<Shared>,
    cmd_tx: &mut Option<mpsc::UnboundedSender<AgentCommand>>,
    notify_rx: &mut mpsc::UnboundedReceiver<()>,
    done_rx: &mut mpsc::Receiver<bool>,
    sigterm_rx: &mut Option<tokio::sync::oneshot::Receiver<()>>,
    shutdown_deadline: &mut Option<tokio::time::Instant>,
) -> Result<ConnectedExit> {
    let (mut reader, mut writer) = stream.into_split();
    if let Some(exit) = handshake_broker(&shared, &mut reader, &mut writer).await? {
        return Ok(exit);
    }
    let peer_protocol = shared.observation.peer_protocol.load(Ordering::Relaxed);
    let mut post_edit = crate::worker_execution::PostEditBrokerSession::attach(
        shared.execution.clone(),
        peer_protocol,
    );
    let mut reader = FrameReader::new(reader);
    let mut btw = shared.btw.subscribe();
    let mut last_sent = 0;
    // `done_rx.recv()` becomes immediately ready forever after its sender is
    // dropped. Settlement is recorded on `shared.crashed_drain` so reconnects
    // and receipt-write failures never lose clean ACP settlement or spin.
    if let Some(execution) = &shared.execution {
        for frame in execution.frames(true) {
            write_frame(&mut writer, execution.sending(&frame)).await?;
        }
    }
    send_outbox(&shared, &mut writer, &mut last_sent).await?;
    if crashed_drain::finish_if_drained(&shared, &mut writer).await? {
        return Ok(ConnectedExit::WorkerDrained);
    }
    let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
    let mut ledger_changed = crashed_drain::subscribe_ledger_changes(&shared);
    loop {
        tokio::select! {
            biased;
            incoming = reader.next() => {
                let Some(frame) = incoming? else {
                    return Ok(ConnectedExit::Disconnected);
                };
                match frame {
                    Frame::ExecutionReply { reply } => {
                        if let Some(execution) = &shared.execution { execution.complete(*reply); }
                    }
                    Frame::PostEditInspectReply { reply } => post_edit.complete_reply(*reply),
                    Frame::WorkerCommand { session_id, command: WorkerCommand::WrapUpHint { session_id: hs, target } } if session_id == shared.session_id && hs == shared.session_id => {
                        shared.wrap_up_hint.set(target);
                    }
                    Frame::WorkerCommand { session_id, command }
                        if session_id == shared.session_id => {
                        if remote_sink::process_broker_command(
                            &shared,
                            cmd_tx,
                            command,
                            &mut writer,
                            &mut last_sent,
                        )
                        .await?
                        {
                            return Ok(ConnectedExit::WorkerDrained);
                        }
                    }
                    Frame::Ack { session_id, worker_epoch, runtime_seq }
                        if session_id == shared.session_id && worker_epoch == shared.worker_epoch => {
                        shared.ack(runtime_seq);
                        if crashed_drain::finish_if_drained(&shared, &mut writer).await? {
                            return Ok(ConnectedExit::WorkerDrained);
                        }
                    }
                    Frame::Replay { session_id, worker_epoch, after_runtime_seq }
                        if session_id == shared.session_id && worker_epoch == shared.worker_epoch => {
                        last_sent = after_runtime_seq;
                        // The broker survives a Controller reconnect, so our
                        // local socket never reconnects. Replay pending target
                        // calls too instead of waiting for their 30s retry.
                        // frames(true) retains request and effect identities.
                        if let Some(execution) = &shared.execution {
                            for frame in execution.frames(true) {
                                write_frame(&mut writer, execution.sending(&frame)).await?;
                            }
                            execution.reconcile_fenced_processes();
                        }
                        send_outbox(&shared, &mut writer, &mut last_sent).await?;
                    }
                    Frame::Heartbeat => {}
                    Frame::Reject { reason } => {
                        return Ok(ConnectedExit::Rejected { reason });
                    }
                    other => tracing::debug!(?other, "ignoring unrelated runtime frame"),
                }
            }
            notified = notify_rx.recv() => {
                send_outbox(&shared, &mut writer, &mut last_sent).await?;
                if (notified.is_none() || shared.crashed_drain.agent_settled().is_some())
                    && crashed_drain::finish_if_drained(&shared, &mut writer).await?
                {
                    return Ok(ConnectedExit::WorkerDrained);
                }
            }
            settled = done_rx.recv(), if shared.crashed_drain.agent_settled().is_none() => {
                shared.crashed_drain.record_agent_settled(settled.unwrap_or(false));
                if crashed_drain::finish_if_drained(&shared, &mut writer).await? {
                    return Ok(ConnectedExit::WorkerDrained);
                }
                send_outbox(&shared, &mut writer, &mut last_sent).await?;
            }
            changed = crashed_drain::wait_ledger_change(&mut ledger_changed) => {
                if changed && crashed_drain::finish_if_drained(&shared, &mut writer).await? {
                    return Ok(ConnectedExit::WorkerDrained);
                }
            }
            _ = heartbeat.tick() => {
                write_frame(&mut writer, &Frame::Heartbeat).await?;
                send_outbox(&shared, &mut writer, &mut last_sent).await?;
                if crashed_drain::finish_if_drained(&shared, &mut writer).await? {
                    return Ok(ConnectedExit::WorkerDrained);
                }
            }
            _ = async {
                if let Some(rx) = sigterm_rx.as_mut() {
                    let _ = rx.await;
                }
            }, if sigterm_rx.is_some() => {
                *sigterm_rx = None;
                execution_launch::trigger_sigterm_settlement(&shared, cmd_tx, shutdown_deadline);
                send_outbox(&shared, &mut writer, &mut last_sent).await?;
            }
            () = async {
                if let Some(deadline) = *shutdown_deadline {
                    tokio::time::sleep_until(deadline).await;
                }
            }, if shutdown_deadline.is_some() => {
                execution_launch::finalize_sigterm_cutoff(&shared);
                let _ = send_outbox(&shared, &mut writer, &mut last_sent).await;
                return Ok(ConnectedExit::WorkerDrained);
            }
            result = btw.recv(), if peer_protocol >= crate::runtime_wire::BTW_PROTOCOL_VERSION => {
                if let Ok(frame) = result { write_frame(&mut writer, &frame).await?; }
            }
            maybe_diag = post_edit.recv(), if post_edit.is_active() => match maybe_diag {
                Some(item) => post_edit.send_or_refuse(item, &mut writer).await?,
                None => post_edit.close_rx(),
            }
        }
    }
}

pub async fn send_outbox<W: tokio::io::AsyncWrite + Unpin>(
    shared: &Shared,
    writer: &mut W,
    last_sent: &mut u64,
) -> Result<()> {
    let pending: Vec<_> = shared
        .outbox
        .lock()
        .range((last_sent.saturating_add(1))..)
        .map(|(seq, event)| (*seq, event.clone()))
        .collect();
    let legacy = shared.observation.peer_protocol.load(Ordering::Relaxed)
        < crate::runtime_wire::SUBAGENT_OBSERVATION_PROTOCOL_VERSION;
    for (seq, mut event) in pending {
        if legacy {
            // An older broker would hand it to a Controller that stores it.
            crate::runtime_wire::retire_observation(&mut event);
        }
        let diagnostics = shared
            .trace_outbox
            .lock()
            .get(&seq)
            .cloned()
            .unwrap_or_default();
        write_frame(
            writer,
            &Frame::WorkerEvent {
                agent_no: None,
                session_id: shared.session_id.clone(),
                worker_epoch: shared.worker_epoch.clone(),
                runtime_seq: seq,
                event,
                diagnostics,
            },
        )
        .await?;
        *last_sent = seq;
    }
    if let Some(execution) = &shared.execution {
        for frame in execution.frames(false) {
            write_frame(writer, execution.sending(&frame)).await?;
        }
    }
    if shared.pending_snapshot_dirty.swap(false, Ordering::AcqRel) {
        write_frame(
            writer,
            &Frame::Snapshot {
                worker: Box::new(shared.snapshot()),
            },
        )
        .await?;
    }
    Ok(())
}

fn turn_prompt_command(
    turn_id: &str,
    command_id: &str,
    acknowledged_uncertain_sequence: Option<u64>,
    blocks: Vec<agent_client_protocol::v1::schema::ContentBlock>,
    cmid: Option<String>,
) -> AgentCommand {
    AgentCommand::TurnPrompt {
        turn_id: turn_id.to_owned(),
        command_id: command_id.to_owned(),
        acknowledged_uncertain_sequence,
        blocks,
        cmid,
    }
}

fn parse_steer_blocks(content: Vec<serde_json::Value>) -> Result<Vec<ContentBlock>, &'static str> {
    let blocks = content
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<ContentBlock>, _>>()
        .map_err(|_| "invalid steering content")?;
    if blocks.is_empty() {
        return Err("empty steering content");
    }
    Ok(blocks)
}

pub fn handle_command(
    shared: &Arc<Shared>,
    cmd_tx: &mut Option<mpsc::UnboundedSender<AgentCommand>>,
    command: WorkerCommand,
) -> Frame {
    let (command_id, agent_command, turn): (String, Option<AgentCommand>, Option<String>) =
        match command {
            WorkerCommand::CancelTurn {
                command_id,
                target,
                cmid,
            } => {
                let snapshot = shared.snapshot();
                if snapshot.worker_epoch != target.worker_epoch
                    || snapshot.current_turn_id.as_deref() != Some(&target.turn_id)
                    || cmd_tx.is_none()
                    || shared.managed_read_only()
                    || !shared.workspace_is_current()
                {
                    return command_ack(
                        shared,
                        command_id,
                        false,
                        Some("cancellation target expired".into()),
                    );
                }
                if !shared.mark_command(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".into()));
                }
                (
                    command_id,
                    Some(AgentCommand::CancelTurn { target, cmid }),
                    None,
                )
            }
            WorkerCommand::Steer {
                command_id,
                worker_epoch,
                turn_id,
                content,
                cmid,
                next_checkpoint,
            } => {
                // This command must never wait for a future worker or turn.
                let snapshot = shared.snapshot();
                if !snapshot.supports_current_turn
                    || (next_checkpoint && !snapshot.delivery_controls.next_checkpoint)
                    || !shared.workspace_is_current()
                    || shared.managed_read_only()
                    || snapshot.worker_epoch != worker_epoch
                    || snapshot.delivery_turn_id() != Some(turn_id.as_str())
                    || cmd_tx.is_none()
                {
                    return command_ack(
                        shared,
                        command_id,
                        false,
                        Some("current turn is unavailable".into()),
                    );
                }
                let blocks = match parse_steer_blocks(content) {
                    Ok(blocks) => blocks,
                    Err(reason) => {
                        return command_ack(shared, command_id, false, Some(reason.into()));
                    }
                };
                if !shared.mark_command(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".into()));
                }
                (
                    command_id,
                    Some(AgentCommand::Steer {
                        blocks,
                        cmid,
                        next_checkpoint,
                        target: Some(crate::send_delivery::DeliveryTarget {
                            worker_epoch,
                            turn_id,
                        }),
                    }),
                    None,
                )
            }
            WorkerCommand::Prompt {
                command_id,
                turn_id,
                content,
                cmid,
                trace,
                echo_artifacts,
                observe_subagents,
                expected_worker_epoch,
                acknowledged_uncertain_sequence,
            } => {
                if shared.seen_commands.lock().contains(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".to_owned()));
                }
                if cmd_tx.is_none() {
                    return command_ack(
                        shared,
                        command_id,
                        false,
                        Some("worker is shutting down".into()),
                    );
                }
                let blocks = decoded_prompt(shared, content, echo_artifacts);
                if blocks.is_empty() {
                    return command_ack(
                        shared,
                        command_id,
                        false,
                        Some("prompt has no valid content blocks".into()),
                    );
                }
                if let Err(reason) = execution_launch::check_prompt_admission(
                    shared,
                    expected_worker_epoch.as_deref(),
                    acknowledged_uncertain_sequence,
                ) {
                    return command_ack(shared, command_id, false, Some(reason));
                }
                shared
                    .observation
                    .enabled
                    .store(observe_subagents, Ordering::Relaxed);
                shared.mark_command(&command_id);
                shared.telemetry.lock().admit(cmid.as_deref(), trace);
                shared.record_prompt_command(cmid.clone(), command_id.clone());
                shared.note_accepted_unstarted_prompt(&command_id);
                let cmd = turn_prompt_command(
                    &turn_id,
                    &command_id,
                    acknowledged_uncertain_sequence,
                    blocks,
                    cmid,
                );
                (command_id, Some(cmd), Some(turn_id))
            }
            WorkerCommand::Cancel { command_id } => {
                if !shared.mark_command(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".to_owned()));
                }
                (command_id, Some(AgentCommand::Cancel), None)
            }
            command @ (WorkerCommand::BtwAsk { .. }
            | WorkerCommand::BtwCancel { .. }
            | WorkerCommand::BtwDiscard { .. }) => {
                return task_controls::btw(shared, cmd_tx.as_ref(), command);
            }
            command @ (WorkerCommand::CancelSubagent { .. }
            | WorkerCommand::CancelAcpTerminal { .. }) => {
                return task_controls::stop(shared, cmd_tx.as_ref(), command);
            }
            WorkerCommand::Permission {
                command_id,
                request_id,
                option_id,
            } => {
                if !shared.mark_command(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".to_owned()));
                }
                (
                    command_id,
                    Some(AgentCommand::Permission {
                        request_id,
                        option_id,
                    }),
                    None,
                )
            }
            WorkerCommand::SetConfigOption {
                command_id,
                config_id,
                value,
            } => {
                // The parent's preset is the one configuration a managed child
                // takes; the ACP command loop applies the same allowlist.
                if shared.managed_read_only() && !shared.preset_options.contains(&config_id) {
                    return command_ack(
                        shared,
                        command_id,
                        false,
                        Some("managed review configuration is immutable".into()),
                    );
                }
                if !shared.mark_command(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".to_owned()));
                }
                (
                    command_id,
                    Some(AgentCommand::SetConfigOption { config_id, value }),
                    None,
                )
            }
            WorkerCommand::Drain => return crashed_drain::handle_drain(shared),
            WorkerCommand::WrapUpHint { .. } => {
                return command_ack(shared, String::new(), true, None);
            }
            WorkerCommand::DrainCrashed {
                command_id,
                worker_epoch,
                acknowledged_uncertain_sequence,
            } => {
                return crashed_drain::handle_drain_crashed(
                    shared,
                    cmd_tx,
                    command_id,
                    worker_epoch,
                    acknowledged_uncertain_sequence,
                );
            }
            WorkerCommand::Stop { command_id } => {
                shared.crashed_drain.mark_terminal_stop();
                if !shared.mark_command(&command_id) {
                    return command_ack(shared, command_id, true, Some("duplicate".to_owned()));
                }
                if let Some(tx) = cmd_tx.take() {
                    shared.forward(&tx, AgentCommand::Cancel);
                }
                return command_ack(shared, command_id, true, None);
            }
        };
    let _ = turn;
    task_controls::forward(shared, cmd_tx.as_ref(), command_id, agent_command)
}

fn decoded_prompt(
    shared: &Shared,
    content: Vec<serde_json::Value>,
    echo_artifacts: bool,
) -> Vec<ContentBlock> {
    if echo_artifacts {
        shared.remember_echo_artifacts(&content);
    }
    if let Some(observer) = &shared.request_observer {
        observer.prompt(&content);
    }
    content
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect()
}

use task_controls::command_ack;

#[cfg(any(test, feature = "test-support"))]
pub fn shared() -> (Arc<Shared>, mpsc::UnboundedReceiver<()>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let workspace_path = std::env::current_dir().expect("current dir");
    let expected_workspace_identity = workspace_identity(&workspace_path);
    (
        Arc::new(Shared {
            btw: tokio::sync::broadcast::channel(256).0,
            session_id: "sess-1".to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            generation: "gen-1".to_owned(),
            executable: Some("/test/cowboy-acp-worker".to_owned()),
            fallback_for: None,
            system: false,
            next_seq: AtomicU64::new(1),
            snapshot: Mutex::new(WorkerSnapshot {
                agent_no: None,
                session_id: "sess-1".to_owned(),
                worker_epoch: "epoch-1".to_owned(),
                generation: "gen-1".to_owned(),
                executable: Some("/test/cowboy-acp-worker".to_owned()),
                launch: None,
                state: WorkerState::Running,
                agent_session_id: None,
                native_thread_materialized: None,
                current_turn_id: None,
                supports_current_turn: false,
                delivery_controls: crate::runtime_wire::DeliveryControls::default(),
                btw: None,
                wrap_up_steering: false,
                supports_subagent_cancel: false,
                last_runtime_seq: 0,
                pending_permissions: vec![],
                config_options: None,
                context_used: Some(0),
                context_size: Some(0),
                pending_prompt_count: 0,
                drain_requested: false,
                exit_detail: None,
                background_tasks: Some(0),
                reports_worker_pins: true,
                worker_pinned_background_tasks: Some(0),
                native_cycle_id: None,
                native_cycle_active: false,
                incarnation: None,
                account_unit: None,
                uncertain_effect: None,
                crashed_drain_active: false,
            }),
            outbox: Mutex::new(BTreeMap::new()),
            trace_outbox: Mutex::default(),
            telemetry: Mutex::default(),
            request_observer: None,
            notify: tx,
            seen_commands: Mutex::new(HashSet::new()),
            prompt_commands: Mutex::new(VecDeque::new()),
            accepted_unstarted_prompts: Mutex::new(HashSet::new()),
            pending_snapshot_dirty: AtomicBool::new(false),
            pending_turn_settlement: Mutex::new(None),
            settlement_seq: AtomicU64::new(0),
            echo_artifacts: Mutex::new(VecDeque::new()),
            workspace_path,
            workspace_identity: expected_workspace_identity,
            execution: None,
            managed_round: None,
            preset_options: std::collections::BTreeSet::new(),
            observation: Observation::default(),
            raw_wrap_up_steering: AtomicBool::new(false),
            wrap_up_hint: Arc::new(crate::acp_wrap_up::WrapUpHintSlot::new()),
            crashed_drain: crashed_drain::State::default(),
        }),
        rx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    #[test]
    fn ended_questions_do_not_block_crash_drain() {
        let (worker, _notifications) = shared();
        worker.emit(RuntimeEvent::TurnStarted {
            turn_id: "current".into(),
            command_id: "current".into(),
        });
        worker.snapshot.lock().pending_permissions.push("q".into());
        for id in ["earlier", "current"] {
            worker.emit(RuntimeEvent::TurnEnded {
                turn_id: id.into(),
                stop_reason: "error: failed".into(),
                usage: None,
            });
            assert_eq!(
                worker.snapshot().pending_permissions.is_empty(),
                id == "current"
            );
        }
        worker.emit(RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some("failed".into()),
        });
        assert!(worker.snapshot().pending_permissions.is_empty());
        worker
            .snapshot
            .lock()
            .pending_permissions
            .push("other".into());
        worker.emit(RuntimeEvent::Status {
            state: WorkerState::Exited,
            detail: None,
        });
        assert!(worker.snapshot().pending_permissions.is_empty());
    }

    #[tokio::test]
    async fn broken_pipe_only_settles_cleanly_after_idle_worker_stop() {
        for (stop, active) in [(true, false), (true, true), (false, false)] {
            let (shared, _notifications) = shared();
            let (tx, mut rx) = mpsc::unbounded_channel();
            if stop {
                assert!(matches!(
                    handle_command(
                        &shared,
                        &mut Some(tx),
                        WorkerCommand::Stop {
                            command_id: "stop".into(),
                        }
                    ),
                    Frame::CommandAck { accepted: true, .. }
                ));
                assert!(matches!(rx.try_recv(), Ok(AgentCommand::Cancel)));
            }
            let result = acp::settle_connection(
                Err(agent_client_protocol::Error::internal_error()
                    .data("Broken pipe (os error 32)")),
                active,
                false,
                &shared.crashed_drain.terminal_stop,
            );
            let sink = RemoteSink {
                shared: Arc::clone(&shared),
            };
            acp::report_agent_exit(
                &result,
                "codex",
                &shared.session_id,
                &sink,
                &mut rx,
                &crate::acp_wrap_up::UndispatchedPrompts::default(),
                &AtomicBool::new(false),
                &Mutex::new(None),
            )
            .await;
            let snapshot = shared.snapshot();
            if stop && !active {
                result.unwrap();
                assert_eq!(snapshot.state, WorkerState::Exited);
                assert_eq!(snapshot.exit_detail, None);
            } else {
                assert_eq!(snapshot.state, WorkerState::Crashed);
                assert_eq!(
                    snapshot.exit_detail,
                    Some(result.as_ref().unwrap_err().to_string())
                );
                assert_eq!(
                    result.unwrap_err().to_string(),
                    r#"acp connection: Internal error: "Broken pipe (os error 32)""#
                );
            }
        }
    }

    #[test]
    fn initial_snapshot_preserves_resumed_thread_and_delivery_capabilities() {
        let mut launch: crate::runtime_wire::StartSession =
            serde_json::from_value(serde_json::json!({
                "session_id": "s-resume",
                "provider": "codex",
                "provider_version": "",
                "provider_generation_digest": "",
                "cwd": "/tmp",
                "generation": "gen-1",
                "agent_session_id": "native-thread-42",
            }))
            .unwrap();
        launch.agent_session_id = Some("native-thread-42".into());
        let resumed = crashed_drain::initial_snapshot(
            "s-resume".into(),
            "epoch-1".into(),
            "gen-1".into(),
            None,
            launch.clone(),
        );
        assert_eq!(
            resumed.agent_session_id.as_deref(),
            Some("native-thread-42")
        );
        assert_eq!(resumed.native_thread_materialized, Some(true));
        assert_eq!(
            resumed.resumable_agent_session_id().as_deref(),
            Some("native-thread-42")
        );
        assert_eq!(
            resumed.delivery_controls.version,
            crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION
        );
        assert!(resumed.delivery_controls.supports_draining_current_turn());
        assert!(resumed.supports_subagent_cancel);

        launch.agent_session_id = None;
        let fresh = crashed_drain::initial_snapshot(
            "s-fresh".into(),
            "epoch-2".into(),
            "gen-1".into(),
            None,
            launch,
        );
        assert_eq!(fresh.agent_session_id, None);
        assert_eq!(fresh.native_thread_materialized, Some(false));
        assert_eq!(
            fresh.delivery_controls.version,
            crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION
        );
        assert!(fresh.delivery_controls.supports_draining_current_turn());
        assert!(fresh.supports_subagent_cancel);
    }

    #[test]
    fn drain_crashed_validates_epoch_state_and_idle_before_stopping_acp() {
        let (shared, _rx) = shared();
        let (tx, mut cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);
        let epoch = shared.worker_epoch.clone();

        shared.snapshot.lock().state = WorkerState::Running;
        let Frame::CommandAck {
            accepted, reason, ..
        } = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::DrainCrashed {
                command_id: "dc-1".into(),
                worker_epoch: epoch.clone(),
                acknowledged_uncertain_sequence: 0,
            },
        )
        else {
            panic!("ack");
        };
        assert!(!accepted);
        assert_eq!(reason.as_deref(), Some("worker is not crashed"));
        assert!(cmd_tx.is_some());

        shared.snapshot.lock().state = WorkerState::Crashed;
        let Frame::CommandAck {
            accepted, reason, ..
        } = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::DrainCrashed {
                command_id: "dc-2".into(),
                worker_epoch: "other-epoch".into(),
                acknowledged_uncertain_sequence: 0,
            },
        )
        else {
            panic!("ack");
        };
        assert!(!accepted);
        assert_eq!(reason.as_deref(), Some("crashed worker epoch changed"));

        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.set_native_cycle("sess-1", Some("cycle-1"));
        shared.emit(RuntimeEvent::TurnStarted {
            turn_id: "t-fail".into(),
            command_id: "c-fail".into(),
        });
        shared.emit(RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some("turn failed while native cycle running".into()),
        });
        assert_eq!(shared.snapshot().native_cycle_id, None);
        assert!(shared.snapshot().native_cycle_active);
        let Frame::CommandAck {
            accepted, reason, ..
        } = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::DrainCrashed {
                command_id: "dc-3".into(),
                worker_epoch: epoch.clone(),
                acknowledged_uncertain_sequence: 0,
            },
        )
        else {
            panic!("ack");
        };
        assert!(!accepted);
        assert_eq!(reason.as_deref(), Some("session has active native work"));
        sink.set_native_cycle("sess-1", None);

        shared
            .snapshot
            .lock()
            .pending_permissions
            .push("perm-1".into());
        let Frame::CommandAck {
            accepted, reason, ..
        } = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::DrainCrashed {
                command_id: "dc-4".into(),
                worker_epoch: epoch.clone(),
                acknowledged_uncertain_sequence: 0,
            },
        )
        else {
            panic!("ack");
        };
        assert!(!accepted);
        assert_eq!(
            reason.as_deref(),
            Some("session is waiting for a permission decision")
        );
        shared.snapshot.lock().pending_permissions.clear();
        shared.outbox.lock().clear();

        let Frame::CommandAck { accepted, .. } = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::DrainCrashed {
                command_id: "dc-5".into(),
                worker_epoch: epoch.clone(),
                acknowledged_uncertain_sequence: 0,
            },
        ) else {
            panic!("ack");
        };
        assert!(accepted);
        assert!(cmd_tx.is_none());
        assert!(!shared.snapshot().drain_requested);
        assert_eq!(
            shared.crashed_drain.active_drain_command_id().as_deref(),
            Some("dc-5")
        );
        assert!(matches!(cmd_rx.try_recv(), Ok(AgentCommand::Cancel)));
        assert!(cmd_rx.try_recv().is_err());

        let before_outbox = shared.outbox.lock().len();
        shared.emit(RuntimeEvent::Status {
            state: WorkerState::Exited,
            detail: None,
        });
        assert_eq!(shared.outbox.lock().len(), before_outbox);
        assert_eq!(shared.snapshot().state, WorkerState::Crashed);

        shared.emit(RuntimeEvent::Error {
            message: "final diagnostic".into(),
        });
        assert_eq!(shared.outbox.lock().len(), before_outbox + 1);

        let Frame::CommandAck {
            accepted, reason, ..
        } = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::Prompt {
                command_id: "p-after-drain".into(),
                turn_id: "t-1".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                cmid: None,
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        )
        else {
            panic!("ack");
        };
        assert!(!accepted);
        assert_eq!(reason.as_deref(), Some("worker is shutting down"));
    }

    #[tokio::test]
    async fn drain_crashed_refuses_unacknowledged_outbox_and_accepts_once_acked() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (shared, mut notify_rx) = shared();
        shared.snapshot.lock().state = WorkerState::Crashed;
        let unacked_seq = shared.emit(RuntimeEvent::Error {
            message: "crash detail before drain".into(),
        });
        let epoch = shared.worker_epoch.clone();
        let (tx, mut cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);
        let (done_tx, mut done_rx) = mpsc::channel(1);

        let worker_shared = Arc::clone(&shared);
        let worker_task = tokio::spawn(async move {
            let stream = UnixStream::connect(&socket).await.unwrap();
            let mut sigterm = None;
            let mut deadline = None;
            connected(
                stream,
                worker_shared,
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm,
                &mut deadline,
            )
            .await
        });

        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = stream.into_split();
        let Some(Frame::Hello { max_protocol, .. }) = read_frame(&mut reader).await.unwrap() else {
            panic!("hello");
        };
        assert_eq!(max_protocol, PROTOCOL_VERSION);
        write_frame(
            &mut writer,
            &Frame::Welcome {
                protocol: PROTOCOL_VERSION,
                workers: Vec::new(),
                controller_epoch: 0,
            },
        )
        .await
        .unwrap();
        let Some(Frame::Snapshot { .. }) = read_non_heartbeat(&mut reader).await else {
            panic!("initial snapshot");
        };
        let Some(Frame::WorkerEvent { runtime_seq, .. }) = read_non_heartbeat(&mut reader).await
        else {
            panic!("buffered outbox event");
        };
        assert_eq!(runtime_seq, unacked_seq);

        write_frame(
            &mut writer,
            &Frame::WorkerCommand {
                session_id: shared.session_id.clone(),
                command: WorkerCommand::DrainCrashed {
                    command_id: "dc-outbox".into(),
                    worker_epoch: epoch.clone(),
                    acknowledged_uncertain_sequence: 0,
                },
            },
        )
        .await
        .unwrap();
        let Some(Frame::CommandAck {
            command_id,
            accepted,
            ..
        }) = read_non_heartbeat(&mut reader).await
        else {
            panic!("drain ack");
        };
        assert_eq!(command_id, "dc-outbox");
        assert!(
            !accepted,
            "DrainCrashed must refuse while outbox still has unacknowledged events"
        );
        assert!(cmd_rx.try_recv().is_err());

        // Once the Controller ACKs the buffered event via normal replay, a new
        // DrainCrashed command is accepted and completes cleanly.
        write_frame(
            &mut writer,
            &Frame::Ack {
                session_id: shared.session_id.clone(),
                worker_epoch: epoch.clone(),
                runtime_seq: unacked_seq,
            },
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        write_frame(
            &mut writer,
            &Frame::WorkerCommand {
                session_id: shared.session_id.clone(),
                command: WorkerCommand::DrainCrashed {
                    command_id: "dc-outbox-2".into(),
                    worker_epoch: epoch.clone(),
                    acknowledged_uncertain_sequence: 0,
                },
            },
        )
        .await
        .unwrap();
        let Some(Frame::CommandAck {
            command_id,
            accepted,
            ..
        }) = read_non_heartbeat(&mut reader).await
        else {
            panic!("second drain ack");
        };
        assert_eq!(command_id, "dc-outbox-2");
        assert!(accepted);
        assert!(matches!(cmd_rx.recv().await, Some(AgentCommand::Cancel)));
        shared.emit(RuntimeEvent::Status {
            state: WorkerState::Exited,
            detail: None,
        });
        done_tx.send(true).await.unwrap();

        let frame = read_non_heartbeat(&mut reader).await;
        let Some(Frame::CrashedDrainCompleted {
            session_id: done_session,
            worker_epoch: done_epoch,
            command_id: done_cmd,
        }) = frame
        else {
            panic!("expected CrashedDrainCompleted completion receipt, got {frame:?}");
        };
        assert_eq!(done_session, shared.session_id);
        assert_eq!(done_epoch, epoch);
        assert_eq!(done_cmd.as_deref(), Some("dc-outbox-2"));
        let outcome = tokio::time::timeout(Duration::from_secs(5), worker_task)
            .await
            .expect("worker drained")
            .unwrap()
            .unwrap();
        assert!(matches!(outcome, ConnectedExit::WorkerDrained));
    }

    async fn read_non_heartbeat<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> Option<Frame> {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match read_frame(reader).await.unwrap() {
                    Some(Frame::Heartbeat) => continue,
                    other => return other,
                }
            }
        })
        .await
        .expect("read_non_heartbeat timed out")
    }

    #[tokio::test]
    async fn acp_panic_never_emits_crashed_drain_completed_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (shared, mut notify_rx) = shared();
        shared.snapshot.lock().state = WorkerState::Crashed;
        let epoch = shared.worker_epoch.clone();
        let (tx, _cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);
        let (done_tx, mut done_rx) = mpsc::channel(1);

        let worker_shared = Arc::clone(&shared);
        let worker_task = tokio::spawn(async move {
            let stream = UnixStream::connect(&socket).await.unwrap();
            let mut sigterm = None;
            let mut deadline = None;
            connected(
                stream,
                worker_shared,
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm,
                &mut deadline,
            )
            .await
        });

        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = stream.into_split();
        let Some(Frame::Hello { .. }) = read_non_heartbeat(&mut reader).await else {
            panic!("hello");
        };
        write_frame(
            &mut writer,
            &Frame::Welcome {
                protocol: PROTOCOL_VERSION,
                workers: Vec::new(),
                controller_epoch: 0,
            },
        )
        .await
        .unwrap();
        let Some(Frame::Snapshot { .. }) = read_non_heartbeat(&mut reader).await else {
            panic!("initial snapshot");
        };
        write_frame(
            &mut writer,
            &Frame::WorkerCommand {
                session_id: shared.session_id.clone(),
                command: WorkerCommand::DrainCrashed {
                    command_id: "dc-panic".into(),
                    worker_epoch: epoch,
                    acknowledged_uncertain_sequence: 0,
                },
            },
        )
        .await
        .unwrap();
        let Some(Frame::CommandAck { accepted: true, .. }) = read_non_heartbeat(&mut reader).await
        else {
            panic!("drain ack");
        };
        drop(done_tx);

        let frame = read_non_heartbeat(&mut reader).await;
        assert!(
            frame.is_none(),
            "ACP panic must close without emitting CrashedDrainCompleted, got {frame:?}"
        );
        let outcome = tokio::time::timeout(Duration::from_secs(5), worker_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(outcome, ConnectedExit::WorkerDrained));
    }

    #[tokio::test]
    async fn reconnect_preserves_clean_acp_settlement_and_replays_drain_decision() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (shared, mut notify_rx) = shared();
        shared.snapshot.lock().state = WorkerState::Crashed;
        let unacked_seq = shared.emit(RuntimeEvent::Error {
            message: "final event before socket drop".into(),
        });
        let epoch = shared.worker_epoch.clone();
        let (tx, mut cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);
        let (done_tx, mut done_rx) = mpsc::channel(1);

        let worker_shared = Arc::clone(&shared);
        let socket_clone = socket.clone();
        let worker_task = tokio::spawn(async move {
            let mut sigterm = None;
            let mut deadline = None;
            let s1 = UnixStream::connect(&socket_clone).await.unwrap();
            let first = connected(
                s1,
                Arc::clone(&worker_shared),
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm,
                &mut deadline,
            )
            .await;
            assert!(
                matches!(first, Ok(ConnectedExit::Disconnected) | Err(_)),
                "expected disconnect on first socket drop"
            );
            let s2 = UnixStream::connect(&socket_clone).await.unwrap();
            connected(
                s2,
                worker_shared,
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm,
                &mut deadline,
            )
            .await
        });

        // Connection 1: send DrainCrashed, worker accepts and ACP settles cleanly,
        // then socket drops BEFORE unacked_seq is ACKed.
        {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut reader, mut writer) = stream.into_split();
            let Some(Frame::Hello { .. }) = read_non_heartbeat(&mut reader).await else {
                panic!("hello 1");
            };
            write_frame(
                &mut writer,
                &Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    workers: Vec::new(),
                    controller_epoch: 0,
                },
            )
            .await
            .unwrap();
            let Some(Frame::Snapshot { .. }) = read_non_heartbeat(&mut reader).await else {
                panic!("snapshot 1");
            };
            let Some(Frame::WorkerEvent { .. }) = read_non_heartbeat(&mut reader).await else {
                panic!("event 1");
            };
            write_frame(
                &mut writer,
                &Frame::Ack {
                    session_id: shared.session_id.clone(),
                    worker_epoch: epoch.clone(),
                    runtime_seq: unacked_seq,
                },
            )
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            let pub_guard = shared.crashed_drain.enter_event_publisher(&shared);
            write_frame(
                &mut writer,
                &Frame::WorkerCommand {
                    session_id: shared.session_id.clone(),
                    command: WorkerCommand::DrainCrashed {
                        command_id: "dc-reconnect".into(),
                        worker_epoch: epoch.clone(),
                        acknowledged_uncertain_sequence: 0,
                    },
                },
            )
            .await
            .unwrap();
            let Some(Frame::CommandAck { accepted: true, .. }) =
                read_non_heartbeat(&mut reader).await
            else {
                panic!("ack 1");
            };
            assert!(matches!(cmd_rx.recv().await, Some(AgentCommand::Cancel)));
            done_tx.send(true).await.unwrap();
            drop(done_tx);
            // Wait until connected() observes clean settlement before dropping socket.
            for _ in 0..50 {
                if shared.crashed_drain.agent_settled() == Some(true) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(shared.crashed_drain.agent_settled(), Some(true));
            drop(reader);
            drop(writer);

            // Connection 2: broker replays DrainCrashed (simulating lost ACK), worker
            // replays accepted=true, settlement publisher finishes, and worker MUST
            // still emit CrashedDrainCompleted instead of misreading closed done_rx!
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("worker reconnected")
                .unwrap();
            let (mut reader, mut writer) = stream.into_split();
            let Some(Frame::Hello { .. }) = read_non_heartbeat(&mut reader).await else {
                panic!("hello 2");
            };
            write_frame(
                &mut writer,
                &Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    workers: Vec::new(),
                    controller_epoch: 0,
                },
            )
            .await
            .unwrap();
            let Some(Frame::Snapshot { .. }) = read_non_heartbeat(&mut reader).await else {
                panic!("snapshot 2");
            };

            write_frame(
                &mut writer,
                &Frame::WorkerCommand {
                    session_id: shared.session_id.clone(),
                    command: WorkerCommand::DrainCrashed {
                        command_id: "dc-reconnect".into(),
                        worker_epoch: epoch.clone(),
                        acknowledged_uncertain_sequence: 0,
                    },
                },
            )
            .await
            .unwrap();
            let Some(Frame::CommandAck {
                command_id,
                accepted,
                reason,
                ..
            }) = read_non_heartbeat(&mut reader).await
            else {
                panic!("replayed drain ack");
            };
            assert_eq!(command_id, "dc-reconnect");
            assert!(accepted);
            assert_eq!(reason, None);
            drop(pub_guard);
            let frame = read_non_heartbeat(&mut reader).await;
            assert!(
                matches!(
                    frame,
                    Some(Frame::CrashedDrainCompleted {
                        ref session_id,
                        ref worker_epoch,
                        ref command_id,
                    }) if session_id == &shared.session_id
                        && worker_epoch == &epoch
                        && command_id.as_deref() == Some("dc-reconnect")
                ),
                "reconnected worker must emit CrashedDrainCompleted after clean settlement, got {frame:?}"
            );
        }

        let outcome = tokio::time::timeout(Duration::from_secs(5), worker_task)
            .await
            .expect("worker drained after reconnect")
            .unwrap()
            .unwrap();
        assert!(matches!(outcome, ConnectedExit::WorkerDrained));
    }

    #[tokio::test]
    async fn sigterm_ends_a_running_worker_cleanly() {
        let stopped = until_terminated("sess-test".into(), std::future::pending()).unwrap();
        rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::TERM)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), stopped)
            .await
            .expect("SIGTERM did not end the worker")
            .unwrap();
    }

    #[tokio::test]
    async fn an_older_broker_never_receives_an_observed_update() {
        let (shared, _rx) = shared();
        shared.observation.enabled.store(true, Ordering::Relaxed);
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.observe_subagent(
            "sess-1",
            "child",
            serde_json::json!({"sessionUpdate": "tool_call"}),
        );
        for (protocol, expected) in [
            (6, crate::runtime_wire::STEERING_RESULT_UPDATE),
            (7, crate::runtime_wire::SUBAGENT_EVENT_UPDATE),
        ] {
            shared
                .observation
                .peer_protocol
                .store(protocol, Ordering::Relaxed);
            let mut bytes = Vec::new();
            let mut last_sent = 0;
            send_outbox(&shared, &mut bytes, &mut last_sent)
                .await
                .unwrap();
            let frame = crate::runtime_wire::read_frame(&mut bytes.as_slice())
                .await
                .unwrap();
            let Some(Frame::WorkerEvent {
                event: RuntimeEvent::Update { update, .. },
                runtime_seq: 1,
                ..
            }) = frame
            else {
                panic!("the observed update keeps its runtime sequence");
            };
            assert_eq!(update["sessionUpdate"], expected);
        }
    }

    #[test]
    fn observed_child_updates_follow_the_prompt_flag_and_never_grow_a_full_outbox() {
        let (shared, _rx) = shared();
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        let update = || serde_json::json!({"sessionUpdate": "tool_call", "toolCallId": "t"});
        sink.observe_subagent("sess-1", "child", update());
        assert!(shared.outbox.lock().is_empty(), "no flag, no observation");
        shared.observation.enabled.store(true, Ordering::Relaxed);
        for _ in 0..OBSERVE_OUTBOX_LIMIT {
            shared.emit(RuntimeEvent::Error {
                message: "unacknowledged".to_owned(),
            });
        }
        sink.observe_subagent("sess-1", "child", update());
        sink.observe_subagent("sess-1", "child", update());
        assert_eq!(shared.outbox.lock().len(), OBSERVE_OUTBOX_LIMIT);
        shared.ack(u64::MAX);
        sink.observe_subagent("sess-1", "child", update());
        let outbox = shared.outbox.lock();
        let Some(RuntimeEvent::Update { update, .. }) = outbox.values().next() else {
            panic!("observed update was not emitted");
        };
        assert_eq!(
            update["sessionUpdate"],
            crate::runtime_wire::SUBAGENT_EVENT_UPDATE
        );
        assert_eq!(update["childSessionId"], "child");
        assert_eq!(update["dropped"], 2);
        assert_eq!(update["update"]["toolCallId"], "t");
        drop(outbox);
        assert!(shared.observation.dropped.lock().is_empty());
    }

    #[test]
    fn remote_sink_startup_capability_discovery_and_hint_target_check_never_deadlock() {
        for (provider, version, digest, managed, expected_eligible) in [
            ("antigravity", "0.2.35", "sha256:abc", false, true),
            ("antigravity", "0.2.35", "sha256:abc", true, false),
            ("codex", "0.9.0", "sha256:def", false, false),
        ] {
            let (shared, _notify) = shared();
            let mut launch_json = serde_json::json!({
                "session_id": "sess-1",
                "provider": provider,
                "provider_version": version,
                "provider_generation_digest": digest,
                "cwd": "/tmp",
                "generation": "gen-1",
            });
            if managed {
                launch_json["execution_binding"] = serde_json::json!({
                    "schema": 1,
                    "phase": "managed_child",
                    "session_id": "sess-1",
                    "parent_session_id": "parent-1",
                    "machine_id": "hawk",
                    "workspace_id": "cowboy",
                    "cwd": "/tmp",
                    "profile": "read_only_v1"
                });
            }
            {
                let mut snap = shared.snapshot.lock();
                snap.current_turn_id = Some("turn-1".into());
                snap.launch = Some(serde_json::from_value(launch_json).unwrap());
            }
            shared.raw_wrap_up_steering.store(true, Ordering::Relaxed);
            shared.observation.peer_protocol.store(
                crate::runtime_wire::WRAP_UP_STEERING_RUNTIME_PROTOCOL_VERSION,
                Ordering::Relaxed,
            );
            let sink = RemoteSink {
                shared: Arc::clone(&shared),
            };
            assert_eq!(
                sink.raw_wrap_up_launch_eligible("sess-1"),
                expected_eligible,
                "{provider}/{managed}"
            );
            shared.recompute_wrap_up_steering();
            assert_eq!(
                shared.snapshot().wrap_up_steering,
                expected_eligible,
                "{provider}/{managed}"
            );
            let target = crate::send_delivery::DeliveryTarget {
                worker_epoch: shared.worker_epoch.clone(),
                turn_id: "turn-1".into(),
            };
            assert_eq!(
                sink.wrap_up_target_matches("sess-1", &target),
                expected_eligible,
                "{provider}/{managed}"
            );
        }
    }

    #[test]
    fn managed_read_only_blocks_configuration_at_worker_admission_and_projection() {
        let (shared, _notify) = shared();
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        let options = serde_json::json!([{"id":"approval_policy","currentValue":"full-access"}]);
        sink.set_config_options("sess-1", options.clone());
        assert_eq!(shared.snapshot().config_options, Some(options.clone()));
        shared.snapshot.lock().launch = Some(
            serde_json::from_value(serde_json::json!({
                "session_id":"sess-1", "provider":"codex", "cwd":"/snapshot", "generation":"gen-1",
                "execution_binding":{
                    "schema":1,"phase":"managed_child","session_id":"sess-1",
                    "parent_session_id":"parent-1","machine_id":"hawk","workspace_id":"cowboy",
                    "cwd":"/snapshot","profile":"read_only_v1"
                }
            }))
            .unwrap(),
        );
        assert!(sink.session_is_managed_read_only("sess-1"));
        assert!(!sink.session_is_managed_read_only("other-session"));
        sink.set_config_options("sess-1", options);
        assert_eq!(
            shared.snapshot().config_options,
            Some(serde_json::json!([]))
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        for _ in 0..2 {
            let ack = handle_command(
                &shared,
                &mut tx,
                WorkerCommand::SetConfigOption {
                    command_id: "widen-permissions".into(),
                    config_id: "approval_policy".into(),
                    value: serde_json::json!("full-access"),
                },
            );
            assert!(matches!(
                ack,
                Frame::CommandAck {
                    accepted: false,
                    ..
                }
            ));
            assert!(rx.try_recv().is_err());
        }
        let ack = handle_command(
            &shared,
            &mut tx,
            WorkerCommand::Cancel {
                command_id: "stop".into(),
            },
        );
        assert!(matches!(ack, Frame::CommandAck { accepted: true, .. }));
        assert!(matches!(rx.try_recv(), Ok(AgentCommand::Cancel)));
    }

    #[test]
    fn a_named_native_cycle_is_a_steering_target_only_without_a_cowboy_turn() {
        let (shared, _notify) = shared();
        shared.snapshot.lock().supports_current_turn = true;
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        let target = |turn: &str| crate::send_delivery::DeliveryTarget {
            worker_epoch: "epoch-1".into(),
            turn_id: turn.into(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        let mut steer = |id: &str, turn: &str| {
            handle_command(
                &shared,
                &mut tx,
                WorkerCommand::Steer {
                    command_id: id.into(),
                    worker_epoch: "epoch-1".into(),
                    turn_id: turn.into(),
                    content: vec![serde_json::json!({"type":"text","text":"correction"})],
                    cmid: id.into(),
                    next_checkpoint: false,
                },
            )
        };
        let accepted = |frame: &Frame| matches!(frame, Frame::CommandAck { accepted: true, .. });
        assert!(!accepted(&steer("none", "native-a")));

        sink.set_native_cycle("sess-1", Some("native-a"));
        assert_eq!(
            shared.snapshot().native_cycle_id.as_deref(),
            Some("native-a")
        );
        assert!(sink.delivery_target_is_current("sess-1", &target("native-a")));
        assert!(!sink.delivery_target_is_current("sess-1", &target("native-b")));
        assert!(!accepted(&steer("other", "native-b")));
        assert!(accepted(&steer("join", "native-a")));
        assert!(matches!(
            rx.try_recv(),
            Ok(AgentCommand::Steer { target: Some(target), .. }) if target.turn_id == "native-a"
        ));

        // A Cowboy turn owns delivery: the cycle's name no longer addresses it.
        shared.emit(RuntimeEvent::TurnStarted {
            turn_id: "turn-1".into(),
            command_id: "command-1".into(),
        });
        assert_eq!(shared.snapshot().native_cycle_id, None);
        assert!(!accepted(&steer("late", "native-a")));

        sink.set_native_cycle("sess-1", Some("native-c"));
        shared.emit(RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: None,
        });
        assert_eq!(shared.snapshot().native_cycle_id, None);
        assert!(rx.try_recv().is_err());
    }

    fn assert_current_turn_admission(
        shared: &Arc<Shared>,
        tx: &mut Option<mpsc::UnboundedSender<AgentCommand>>,
        rx: &mut mpsc::UnboundedReceiver<AgentCommand>,
        case: &str,
        target: &crate::send_delivery::DeliveryTarget,
        expected: [bool; 2],
    ) {
        for (index, command) in [
            WorkerCommand::Steer {
                command_id: format!("{case}-steer"),
                worker_epoch: target.worker_epoch.clone(),
                turn_id: target.turn_id.clone(),
                content: vec![serde_json::json!({"type":"text","text":"correction"})],
                cmid: case.into(),
                next_checkpoint: true,
            },
            WorkerCommand::CancelTurn {
                command_id: format!("{case}-cancel"),
                target: target.clone(),
                cmid: case.into(),
            },
        ]
        .into_iter()
        .enumerate()
        {
            let ack = handle_command(shared, tx, command);
            assert!(
                matches!(ack, Frame::CommandAck { accepted, .. } if accepted == expected[index]),
                "{case}: {ack:?}"
            );
            if expected[index] {
                let command = rx.try_recv().unwrap();
                match index {
                    0 => assert!(matches!(command, AgentCommand::Steer {
                        target: Some(actual), cmid, next_checkpoint: true, ..
                    } if &actual == target && cmid == case)),
                    _ => assert!(matches!(command, AgentCommand::CancelTurn {
                        target: actual, cmid,
                    } if &actual == target && cmid == case)),
                }
            }
            assert!(rx.try_recv().is_err(), "{case}: unexpected command");
        }
    }

    #[test]
    fn rollout_drain_current_turn_worker_admission() {
        use crate::send_delivery::DeliveryTarget;

        let (shared, _notify) = shared();
        {
            let mut snapshot = shared.snapshot.lock();
            snapshot.supports_current_turn = true;
            snapshot.delivery_controls.version =
                crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION;
            snapshot.delivery_controls.next_checkpoint = true;
            snapshot.worker_pinned_background_tasks = Some(1);
        }
        let target = DeliveryTarget {
            worker_epoch: "epoch-1".into(),
            turn_id: "turn-1".into(),
        };
        shared.emit(RuntimeEvent::TurnStarted {
            turn_id: target.turn_id.clone(),
            command_id: "prompt".into(),
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        assert!(matches!(
            handle_command(&shared, &mut tx, WorkerCommand::Drain),
            Frame::CommandAck { accepted: true, .. }
        ));
        assert!(shared.snapshot().drain_requested);
        assert_eq!(shared.snapshot().state, WorkerState::Busy);
        assert_current_turn_admission(&shared, &mut tx, &mut rx, "busy", &target, [true, true]);

        for (case, stale) in [
            (
                "stale-epoch",
                DeliveryTarget {
                    worker_epoch: "old-epoch".into(),
                    ..target.clone()
                },
            ),
            (
                "stale-turn",
                DeliveryTarget {
                    turn_id: "old-turn".into(),
                    ..target.clone()
                },
            ),
        ] {
            assert_current_turn_admission(&shared, &mut tx, &mut rx, case, &stale, [false, false]);
        }
        shared.snapshot.lock().delivery_controls.next_checkpoint = false;
        assert_current_turn_admission(
            &shared,
            &mut tx,
            &mut rx,
            "checkpoint",
            &target,
            [false, true],
        );
        shared.snapshot.lock().delivery_controls.next_checkpoint = true;

        shared.emit(RuntimeEvent::TurnEnded {
            turn_id: target.turn_id.clone(),
            stop_reason: "cancelled".into(),
            usage: None,
        });
        shared.emit(RuntimeEvent::Status {
            state: WorkerState::Running,
            detail: None,
        });
        assert_eq!(shared.snapshot().state, WorkerState::Draining);
        assert_current_turn_admission(&shared, &mut tx, &mut rx, "idle", &target, [false, false]);

        let native = DeliveryTarget {
            turn_id: "native-cycle".into(),
            ..target.clone()
        };
        shared.emit(RuntimeEvent::Update {
            update: crate::runtime_wire::native_cycle_update(Some(&native.turn_id)),
            cmid: None,
        });
        assert_current_turn_admission(&shared, &mut tx, &mut rx, "native", &native, [true, false]);

        let next = DeliveryTarget {
            turn_id: "turn-2".into(),
            ..target
        };
        shared.emit(RuntimeEvent::TurnStarted {
            turn_id: next.turn_id.clone(),
            command_id: "next-prompt".into(),
        });
        assert_current_turn_admission(&shared, &mut tx, &mut rx, "next", &next, [true, true]);
        assert!(matches!(
            handle_command(
                &shared,
                &mut tx,
                WorkerCommand::Stop {
                    command_id: "stop".into()
                }
            ),
            Frame::CommandAck { accepted: true, .. }
        ));
        assert!(tx.is_none());
        assert!(matches!(rx.try_recv(), Ok(AgentCommand::Cancel)));
        // The cached turn has not settled yet; even a duplicate delivery
        // command cannot reuse its earlier acknowledgement during shutdown.
        assert_current_turn_admission(&shared, &mut tx, &mut rx, "next", &next, [false, false]);
    }

    #[test]
    fn managed_read_only_admits_only_the_preset_options() {
        let (mut shared, _notify) = shared();
        Arc::get_mut(&mut shared)
            .unwrap()
            .preset_options
            .insert("model".to_owned());
        shared.snapshot.lock().launch = Some(
            serde_json::from_value(serde_json::json!({
                "session_id":"sess-1", "provider":"codex", "cwd":"/snapshot", "generation":"gen-1",
                "execution_binding":{
                    "schema":1,"phase":"managed_child","session_id":"sess-1",
                    "parent_session_id":"parent-1","machine_id":"hawk","workspace_id":"cowboy",
                    "cwd":"/snapshot","profile":"read_only_v1"
                }
            }))
            .unwrap(),
        );
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.set_config_options(
            "sess-1",
            serde_json::json!([
                {"id":"model","currentValue":"chosen"},
                {"id":"approval_policy","currentValue":"full-access"}
            ]),
        );
        assert_eq!(
            shared.snapshot().config_options,
            Some(serde_json::json!([
                {"id":"model","currentValue":"chosen"}
            ]))
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        let mut set = |command_id: &str, config_id: &str| {
            handle_command(
                &shared,
                &mut tx,
                WorkerCommand::SetConfigOption {
                    command_id: command_id.into(),
                    config_id: config_id.into(),
                    value: serde_json::json!("value"),
                },
            )
        };
        assert!(matches!(
            set("preset-model", "model"),
            Frame::CommandAck { accepted: true, .. }
        ));
        assert!(matches!(
            set("widen-permissions", "approval_policy"),
            Frame::CommandAck {
                accepted: false,
                ..
            }
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(AgentCommand::SetConfigOption { config_id, .. }) if config_id == "model"
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn trace_outbox_is_bounded_without_blocking_events_and_ack_releases_capacity() {
        use crate::runtime_trace::{TraceCarrier, TraceContext};

        let (shared, _notify) = shared();
        let turn = |id: &str| {
            let trace = TraceCarrier::new(
                TraceContext::from_browser(
                    "00-11111111111111111111111111111111-2222222222222222-01",
                )
                .unwrap(),
            );
            {
                let mut telemetry = shared.telemetry.lock();
                telemetry.admit(Some(id), Some(trace));
                telemetry.started(Some(id));
                telemetry.completed(Some(id), "EndTurn");
            }
            shared.emit(RuntimeEvent::TurnEnded {
                usage: None,
                turn_id: id.into(),
                stop_reason: "EndTurn".into(),
            })
        };
        for i in 0..256 {
            turn(&i.to_string());
        }
        assert_eq!(shared.trace_outbox.lock().len(), 128);
        assert!(
            shared
                .trace_outbox
                .lock()
                .values()
                .all(|spans| spans.len() <= 4)
        );
        assert_eq!(
            shared.outbox.lock().len(),
            256,
            "business events survive diagnostic saturation"
        );
        let last_traced = *shared.trace_outbox.lock().last_key_value().unwrap().0;
        shared.ack(last_traced);
        assert!(shared.trace_outbox.lock().is_empty());
        assert_eq!(shared.outbox.lock().len(), 128);
        let seq = turn("fresh");
        assert_eq!(shared.trace_outbox.lock().len(), 1);
        shared.ack(seq);
        assert!(shared.outbox.lock().is_empty());
        assert!(shared.trace_outbox.lock().is_empty());
    }

    use super::shared;

    #[tokio::test]
    async fn controller_replay_resends_pending_execution_without_worker_reconnect() {
        use futures::SinkExt as _;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

        let root = tempfile::Builder::new()
            .prefix("cw-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = root.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (mut shared, notify_rx) = shared();
        let binding: crate::execution_environment::BindingV1 = serde_json::from_value(
            serde_json::json!({
                "schema": 1, "id": "binding", "revision": 1,
                "runtime": {"machine_id": "runtime", "cwd": "/runtime"},
                "environment": {"machine_id": "target", "id": "environment",
                    "incarnation": "incarnation", "executor_digest": format!("sha256:{}", "a".repeat(64)), "protocol": 1},
                "workspace": {"id": "project", "worktree_id": "session", "source_path": "/source", "cwd": "/target"},
                "access": "project"
            }),
        ).unwrap();
        let execution = crate::worker_execution::Client::new(
            "sess-1".into(),
            "epoch-1".into(),
            binding,
            shared.notify.clone(),
        );
        let endpoint =
            crate::worker_execution::Endpoint::start(Arc::clone(&execution), root.path())
                .await
                .unwrap();
        Arc::get_mut(&mut shared).unwrap().execution = Some(execution);
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (_done_tx, mut done_rx) = mpsc::channel(1);
        let worker = tokio::spawn(async move {
            connection_loop(&socket, shared, cmd_tx, notify_rx, &mut done_rx, None).await
        });
        let (mut broker, _) = listener.accept().await.unwrap();
        assert!(matches!(
            read_frame(&mut broker).await.unwrap(),
            Some(Frame::Hello { .. })
        ));
        write_frame(
            &mut broker,
            &Frame::Welcome {
                protocol: PROTOCOL_VERSION,
                controller_epoch: 1,
                workers: vec![],
            },
        )
        .await
        .unwrap();
        let descriptor: serde_json::Value =
            serde_json::from_slice(&std::fs::read(endpoint.descriptor().unwrap()).unwrap())
                .unwrap();
        let mut request = descriptor["endpoint"]
            .as_str()
            .unwrap()
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", descriptor["bearer_token"].as_str().unwrap())
                .parse()
                .unwrap(),
        );
        let (mut native, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        native
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({"id": 1, "method": "initialize", "params": {}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let initial = loop {
            let frame = read_frame(&mut broker).await.unwrap().unwrap();
            if matches!(frame, Frame::ExecutionRequest { .. }) {
                break frame;
            }
        };
        // Drop the reply upstream while keeping the worker's socket alive.
        // This is the Replay the broker sends when a Controller reattaches.
        write_frame(
            &mut broker,
            &Frame::Replay {
                session_id: "sess-1".into(),
                worker_epoch: "epoch-1".into(),
                after_runtime_seq: 0,
            },
        )
        .await
        .unwrap();
        let replay = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let frame = read_frame(&mut broker).await.unwrap().unwrap();
                if matches!(frame, Frame::ExecutionRequest { .. }) {
                    break frame;
                }
            }
        })
        .await
        .expect("Controller reconnect must not wait for the 30s retry");
        assert_eq!(replay, initial, "preserve the original request identity");
        worker.abort();
        let _ = worker.await;
    }

    #[tokio::test]
    async fn broker_rejection_is_terminal_and_is_not_retried() {
        // macOS limits Unix-domain socket paths to 103 bytes. TMPDIR commonly
        // points into a long /var/folders path there, so keep this hermetic
        // broker fixture under the short, standard Unix temporary directory.
        let root = PathBuf::from("/tmp").join(format!("cw-{}", generated_epoch()));
        std::fs::create_dir_all(&root).expect("create socket directory");
        let socket = root.join("broker.sock");
        let listener = UnixListener::bind(&socket).expect("bind broker socket");
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept worker");
            assert!(matches!(
                read_frame(&mut stream).await.expect("read worker hello"),
                Some(Frame::Hello {
                    role: PeerRole::Worker,
                    ..
                })
            ));
            write_frame(
                &mut stream,
                &Frame::Reject {
                    reason: "duplicate worker epoch".to_owned(),
                },
            )
            .await
            .expect("reject worker");
            assert!(
                tokio::time::timeout(Duration::from_millis(250), listener.accept())
                    .await
                    .is_err(),
                "a rejected worker must not reconnect"
            );
        });

        let (shared, notify_rx) = shared();
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (_done_tx, mut done_rx) = mpsc::channel(1);
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            connection_loop(&socket, shared, cmd_tx, notify_rx, &mut done_rx, None),
        )
        .await
        .expect("rejected worker exits promptly")
        .expect_err("broker rejection is terminal");
        assert!(
            error
                .to_string()
                .contains("Machine broker rejected worker: duplicate worker epoch")
        );
        broker.await.expect("broker task");
        std::fs::remove_file(&socket).expect("remove broker socket");
        std::fs::remove_dir(&root).expect("remove socket directory");
    }

    #[tokio::test]
    async fn stop_with_a_final_event_drains_once_without_reconnecting() {
        let root = PathBuf::from("/tmp").join(format!("cw-{}", generated_epoch()));
        std::fs::create_dir_all(&root).expect("create socket directory");
        let socket = root.join("broker.sock");
        let listener = UnixListener::bind(&socket).expect("bind broker socket");
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept worker");
            assert!(matches!(
                read_frame(&mut stream).await.expect("read worker hello"),
                Some(Frame::Hello {
                    role: PeerRole::Worker,
                    ..
                })
            ));
            write_frame(
                &mut stream,
                &Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    controller_epoch: 1,
                    workers: Vec::new(),
                },
            )
            .await
            .expect("welcome worker");
            assert!(matches!(
                read_frame(&mut stream).await.expect("read worker snapshot"),
                Some(Frame::Snapshot { .. })
            ));
            write_frame(
                &mut stream,
                &Frame::WorkerCommand {
                    session_id: "sess-1".to_owned(),
                    command: WorkerCommand::Stop {
                        command_id: "delete-sess-1".to_owned(),
                    },
                },
            )
            .await
            .expect("stop worker");

            let mut saw_final_event = false;
            let mut saw_stop_ack = false;
            loop {
                let frame = tokio::time::timeout(Duration::from_secs(1), read_frame(&mut stream))
                    .await
                    .expect("stopped worker frame timeout")
                    .expect("read stopped worker frame");
                let Some(frame) = frame else { break };
                match frame {
                    Frame::WorkerEvent {
                        agent_no: _,
                        session_id,
                        worker_epoch,
                        runtime_seq,
                        event:
                            RuntimeEvent::Status {
                                state: WorkerState::Exited,
                                ..
                            },
                        ..
                    } => {
                        saw_final_event = true;
                        write_frame(
                            &mut stream,
                            &Frame::Ack {
                                session_id,
                                worker_epoch,
                                runtime_seq,
                            },
                        )
                        .await
                        .expect("ack final worker event");
                    }
                    Frame::CommandAck {
                        command_id,
                        accepted: true,
                        ..
                    } if command_id == "delete-sess-1" => saw_stop_ack = true,
                    _ => {}
                }
            }
            assert!(saw_final_event, "stopped worker must publish Exited");
            assert!(saw_stop_ack, "stopped worker must ACK Stop");
            assert!(
                tokio::time::timeout(Duration::from_millis(250), listener.accept())
                    .await
                    .is_err(),
                "a drained worker must not reconnect"
            );
        });

        let (shared, notify_rx) = shared();
        let acp_shared = Arc::clone(&shared);
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (done_tx, mut done_rx) = mpsc::channel(1);
        let acp = tokio::spawn(async move {
            assert!(matches!(cmd_rx.recv().await, Some(AgentCommand::Cancel)));
            acp_shared.emit(RuntimeEvent::Status {
                state: WorkerState::Exited,
                detail: None,
            });
            done_tx.send(true).await.expect("signal ACP completion");
        });
        tokio::time::timeout(
            Duration::from_secs(2),
            connection_loop(&socket, shared, cmd_tx, notify_rx, &mut done_rx, None),
        )
        .await
        .expect("stopped worker exits promptly")
        .expect("stopped worker drains cleanly");
        acp.await.expect("ACP simulation");
        broker.await.expect("broker task");
        std::fs::remove_file(&socket).expect("remove broker socket");
        std::fs::remove_dir(&root).expect("remove socket directory");
    }

    #[test]
    fn event_ack_prunes_only_acknowledged_prefix() {
        let (shared, _rx) = shared();
        shared.emit(RuntimeEvent::Error {
            message: "a".to_owned(),
        });
        shared.emit(RuntimeEvent::Error {
            message: "b".to_owned(),
        });
        shared.emit(RuntimeEvent::Error {
            message: "c".to_owned(),
        });
        shared.ack(2);
        assert_eq!(
            shared.outbox.lock().keys().copied().collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn duplicate_command_id_never_reaches_acp_twice() {
        let (shared, _rx) = shared();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        let command = || WorkerCommand::Cancel {
            command_id: "cmd-1".to_owned(),
        };
        let first = handle_command(&shared, &mut tx, command());
        let duplicate = handle_command(&shared, &mut tx, command());
        assert!(matches!(first, Frame::CommandAck { accepted: true, .. }));
        assert!(
            matches!(duplicate, Frame::CommandAck { accepted: true, reason: Some(reason), .. } if reason == "duplicate")
        );
        assert!(matches!(rx.try_recv(), Ok(AgentCommand::Cancel)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn delegation_goal_survives_worker_prompt_command_admission() {
        use crate::runtime_wire::delegation_goal::DelegationGoal;
        let (shared, _rx) = shared();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        let goal = DelegationGoal {
            objective: "Ship the task".into(),
            token_budget: Some(123),
        };
        let cmid = format!("execution-initial:{}", shared.session_id);
        let command: WorkerCommand = serde_json::from_value(serde_json::json!({
            "command":"prompt","command_id":"goal-cmd","turn_id":"goal-turn",
            "cmid":cmid,"content":[goal.initial_block("original brief".into())],
        }))
        .unwrap();
        assert!(matches!(
            handle_command(&shared, &mut tx, command),
            Frame::CommandAck { accepted: true, .. }
        ));
        let AgentCommand::TurnPrompt {
            mut blocks,
            cmid: received,
            ..
        } = rx.try_recv().unwrap()
        else {
            panic!("worker prompt");
        };
        assert_eq!(received.as_deref(), Some(cmid.as_str()));
        assert_eq!(DelegationGoal::take(&mut blocks, true), Some(goal));
        assert_eq!(blocks, vec![ContentBlock::from("original brief")]);
    }

    fn delegation_worker_args() -> WorkerArgs {
        serde_json::from_value(serde_json::json!({
            "socket":"/tmp/cowboy-fixture.sock",
            "session_id":"delegate", "provider":"codex",
            "provider_version":"fixture", "provider_generation_digest":"sha256:fixture",
            "provider_account_id":"default", "cwd":"/tmp", "system":false,
            "generation":"fixture",
            "delegation_launch":{"profile":"executor_v1","codex":{
                "memory_recall":true,"web_search":"live","service_tier":"fast",
                "fast_mode":true,"goal_token_budget":123
            }}
        }))
        .unwrap()
    }

    #[test]
    fn initial_config_preferences_are_launch_arguments_not_retained_worker_state() {
        let mut args = delegation_worker_args();
        assert!(args.initial_config_preferences.is_none());
        args.initial_config_preferences = Some(
            serde_json::from_value(serde_json::json!({
                "model":"preferred", "enabled":true
            }))
            .unwrap(),
        );
        let decoded: WorkerArgs =
            serde_json::from_value(serde_json::to_value(&args).unwrap()).unwrap();
        assert_eq!(
            decoded.initial_config_preferences,
            args.initial_config_preferences
        );
        let launch = execution_launch::worker_launch_declaration(&decoded, None, None, None);
        assert!(launch.initial_config_preferences.is_none());
        let snapshot = serde_json::to_value(launch).unwrap();
        assert!(snapshot.get("initial_config_preferences").is_none());
        assert!(
            serde_json::from_value::<crate::runtime_wire::StartSession>(snapshot)
                .unwrap()
                .initial_config_preferences
                .is_none()
        );
    }

    #[test]
    fn delegation_worker_args_and_launch_snapshot_round_trip_with_closed_env() {
        let mut args = delegation_worker_args();
        let launch = execution_launch::worker_launch_declaration(&args, None, None, None);
        assert_eq!(launch.delegation_launch, args.delegation_launch);
        let serialized = serde_json::to_value(&args).unwrap();
        let decoded: WorkerArgs = serde_json::from_value(serialized.clone()).unwrap();
        assert_eq!(decoded.delegation_launch, args.delegation_launch);
        let snapshot = serde_json::to_value(&launch).unwrap();
        assert_eq!(
            snapshot["delegation_launch"],
            serialized["delegation_launch"]
        );
        let decoded: crate::runtime_wire::StartSession = serde_json::from_value(snapshot).unwrap();
        assert_eq!(decoded.delegation_launch, args.delegation_launch);

        let mut spec = provider::remote_generation("codex").unwrap();
        let config = args
            .delegation_launch
            .as_mut()
            .unwrap()
            .codex
            .as_mut()
            .unwrap();
        execution_launch::apply_delegation_config(&mut spec, Some(config)).unwrap();
        assert_eq!(spec.env["COWBOY_CODEX_DELEGATION_MEMORY_RECALL"], "1");
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&spec.env["COWBOY_CODEX_DELEGATION_CONFIG_ARGS"])
                .unwrap(),
            ["-c", "web_search=\"live\"", "-c", "service_tier=\"fast\""]
        );
        config.memory_recall = Some(false);
        config.web_search = None;
        config.service_tier = None;
        execution_launch::apply_delegation_config(&mut spec, Some(config)).unwrap();
        for name in [
            "COWBOY_CODEX_DELEGATION_MEMORY_RECALL",
            "COWBOY_CODEX_DELEGATION_CONFIG_ARGS",
        ] {
            assert!(!spec.env.contains_key(name));
            assert!(spec.removes_inherited_env(name));
        }
        config.goal_token_budget = Some(0);
        assert!(execution_launch::apply_delegation_config(&mut spec, Some(config)).is_err());
        args.delegation_launch = None;
        assert!(
            serde_json::to_value(&args)
                .unwrap()
                .get("delegation_launch")
                .is_none()
        );
        assert!(
            execution_launch::worker_launch_declaration(&args, None, None, None)
                .delegation_launch
                .is_none()
        );
        let old = serde_json::to_value(execution_launch::worker_launch_declaration(
            &args, None, None, None,
        ))
        .unwrap();
        assert!(old.get("delegation_launch").is_none());
        assert!(
            serde_json::from_value::<crate::runtime_wire::StartSession>(old)
                .unwrap()
                .delegation_launch
                .is_none()
        );
    }

    #[tokio::test]
    async fn delegation_worker_launch_requires_signed_profile_not_interactive_fallback() {
        // The shared Rust test graph removes COWBOY_PROVIDER_PACKAGE_PATH.
        // provider::prepare would otherwise accept the ordinary legacy Codex
        // path; the requested delegation profile must refuse that launch.
        let error = prepare_worker_launch(&delegation_worker_args())
            .await
            .err()
            .expect("no signed delegation package");
        assert!(
            error.to_string().contains("exact signed Provider package"),
            "{error:#}"
        );
    }

    #[test]
    fn prompt_turn_start_defers_until_acp_begins_turn_and_binds_explicit_turn_id() {
        let (shared, _rx) = shared();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        let ack_a = handle_command(
            &shared,
            &mut tx,
            WorkerCommand::Prompt {
                command_id: "cmd-a".to_owned(),
                trace: None,
                turn_id: "turn-a".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "hello a"})],
                cmid: Some("cmid-a".to_owned()),
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert!(matches!(ack_a, Frame::CommandAck { accepted: true, .. }));
        // R3-#3 & R4-#3: Accepting a prompt onto cmd_tx must NOT prematurely emit
        // TurnStarted or overwrite current_turn_id before ACP acquires prompt_lock,
        // while still reflecting pending_prompt_count == 1 so owns_in_flight_turn() is true.
        assert_eq!(shared.snapshot().current_turn_id, None);
        assert_eq!(shared.snapshot().pending_prompt_count, 1);
        assert!(shared.snapshot().owns_in_flight_turn());
        assert!(shared.outbox.lock().is_empty());
        assert!(matches!(
            rx.try_recv(),
            Ok(AgentCommand::TurnPrompt { ref turn_id, ref command_id, .. })
                if turn_id == "turn-a" && command_id == "cmd-a"
        ));

        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.begin_turn(&shared.session_id, "turn-a", "cmd-a", None)
            .unwrap();
        assert_eq!(shared.snapshot().current_turn_id.as_deref(), Some("turn-a"));
        assert_eq!(shared.snapshot().state, WorkerState::Busy);
        assert_eq!(shared.snapshot().pending_prompt_count, 0);

        // Prompt B arrives while Turn A is still active: must NOT clobber Turn A's ID.
        let ack_b = handle_command(
            &shared,
            &mut tx,
            WorkerCommand::Prompt {
                command_id: "cmd-b".to_owned(),
                trace: None,
                turn_id: "turn-b".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "hello b"})],
                cmid: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert!(matches!(ack_b, Frame::CommandAck { accepted: true, .. }));
        assert_eq!(shared.snapshot().pending_prompt_count, 1);
        assert_eq!(
            shared.snapshot().current_turn_id.as_deref(),
            Some("turn-a"),
            "accepting prompt B must never overwrite active turn A's ID"
        );

        // Turn A completes explicitly bound to turn-a, then B is salvaged with cmd-b.
        sink.end_turn(
            &shared.session_id,
            Some("turn-a"),
            None,
            "EndTurn".to_owned(),
        );
        sink.requeue_prompt_with_command_id(
            &shared.session_id,
            "hello b".to_owned(),
            vec![serde_json::json!({"type": "text", "text": "hello b"})],
            None,
            Some("cmd-b".to_owned()),
        );
        assert_eq!(shared.snapshot().pending_prompt_count, 0);
        let events: Vec<_> = shared.outbox.lock().values().cloned().collect();
        assert!(matches!(
            events.first(),
            Some(RuntimeEvent::TurnStarted { turn_id, command_id })
                if turn_id == "turn-a" && command_id == "cmd-a"
        ));
        assert!(matches!(
            events.get(1),
            Some(RuntimeEvent::TurnEnded { turn_id, .. }) if turn_id == "turn-a"
        ));
        assert!(matches!(
            events.get(2),
            Some(RuntimeEvent::UndeliveredPrompt { command_id, cmid: None, .. })
                if command_id == "cmd-b"
        ));
    }

    #[test]
    fn prompt_echo_references_images_the_controller_already_stored() {
        use base64::Engine as _;

        let (shared, _notify) = shared();
        let (tx, _rx) = mpsc::unbounded_channel();
        let image = |byte: u8| {
            serde_json::json!({
                "type": "image",
                "mimeType": "image/jpeg",
                "data": base64::engine::general_purpose::STANDARD.encode(vec![byte; 40_000]),
            })
        };
        handle_command(
            &shared,
            &mut Some(tx),
            WorkerCommand::Prompt {
                command_id: "cmd-1".to_owned(),
                trace: None,
                turn_id: "turn-1".to_owned(),
                content: vec![image(1)],
                cmid: Some("c-1".to_owned()),
                echo_artifacts: true,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        let echo = |content: serde_json::Value| Event::Update {
            update: serde_json::json!({"sessionUpdate": "user_message_chunk", "content": content}),
        };
        sink.push_tagged("sess-1", echo(image(1)), Some("c-1".to_owned()));
        sink.push_tagged("sess-1", echo(image(2)), None);
        sink.push(
            "sess-1",
            Event::Update {
                update: serde_json::json!({"sessionUpdate": "tool_call_update", "content": image(1)}),
            },
        );

        let contents: Vec<serde_json::Value> = shared
            .outbox
            .lock()
            .values()
            .filter_map(|event| match event {
                RuntimeEvent::Update { update, .. } => Some(update["content"].clone()),
                _ => None,
            })
            .collect();
        assert_eq!(contents.len(), 3);
        assert!(contents[0].get("data").is_none());
        assert_eq!(
            contents[0][crate::artifacts::ECHO_ARTIFACT_FIELD],
            crate::artifacts::large_image_digest(image(1)["data"].as_str().unwrap()).unwrap()
        );
        assert_eq!(contents[1], image(2), "an unstored image stays inline");
        assert_eq!(contents[2], image(1), "only prompt echoes are referenced");
    }

    #[test]
    fn stale_running_status_does_not_clear_active_turn() {
        let (shared, _rx) = shared();
        shared.emit(RuntimeEvent::TurnStarted {
            turn_id: "turn-1".to_owned(),
            command_id: "cmd-1".to_owned(),
        });
        shared.emit(RuntimeEvent::Status {
            state: WorkerState::Running,
            detail: None,
        });

        let snapshot = shared.snapshot();
        assert_eq!(snapshot.current_turn_id.as_deref(), Some("turn-1"));
        assert_eq!(snapshot.state, WorkerState::Running);
    }

    #[test]
    fn reported_context_size_is_bounded_by_the_selected_session_budget() {
        let (shared, _rx) = shared();
        shared.snapshot.lock().launch = Some(crate::runtime_wire::StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-1".to_owned(),
            provider: "codex-deepseek".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/work".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: Some(680_000),
            auto_compact_token_limit: Some(646_000),
            cache_protection: Some(true),
            generation: "gen-1".to_owned(),
            fallback_for: None,
            adopt_only: false,
            execution_binding: None,
            extensions: None,
            mcp_plan: None,
            native_fork: None,
            subagent_policy: None,
            swarm_policy: None,
            workflow_agent_policy: None,
            delegation_launch: None,
            initial_config_preferences: None,
        });
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.set_session_usage(
            "sess-1",
            crate::agent_model::SessionUsage {
                used: 320_000,
                size: 1_048_576,
                raw: serde_json::json!({"providerSize": 1_048_576}),
                observed_at_ms: 42,
                compacted_at_ms: None,
            },
        );

        assert!(matches!(
            shared.outbox.lock().get(&1),
            Some(RuntimeEvent::ContextUsage {
                used: 320_000,
                size: 680_000,
                observed_at_ms: 42,
                ..
            })
        ));
        assert_eq!(shared.snapshot().context_size, Some(680_000));
    }

    #[test]
    fn requeue_prompt_emits_original_prompt_command_id() {
        let (shared, _rx) = shared();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut tx = Some(tx);
        let ack = handle_command(
            &shared,
            &mut tx,
            WorkerCommand::Prompt {
                command_id: "cmd-notice-42".to_owned(),
                trace: None,
                turn_id: "turn-42".to_owned(),
                content: vec![serde_json::json!({"type": "text", "text": "notice body"})],
                cmid: Some("call-notice:call-42".to_owned()),
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert!(matches!(ack, Frame::CommandAck { accepted: true, .. }));
        assert!(matches!(rx.try_recv(), Ok(AgentCommand::TurnPrompt { .. })));

        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.requeue_prompt(
            "sess-1",
            "notice body".to_owned(),
            vec![],
            Some("call-notice:call-42".to_owned()),
        );
        let undelivered = shared.outbox.lock().values().find_map(|event| match event {
            RuntimeEvent::UndeliveredPrompt {
                command_id, cmid, ..
            } => Some((command_id.clone(), cmid.clone())),
            _ => None,
        });
        assert_eq!(
            undelivered,
            Some((
                "cmd-notice-42".to_owned(),
                Some("call-notice:call-42".to_owned()),
            )),
            "worker-produced UndeliveredPrompt must carry the original WorkerCommand::Prompt command_id"
        );
    }

    #[test]
    fn workspace_identity_detects_same_path_replacement() {
        let root =
            std::env::temp_dir().join(format!("cowboy-worker-workspace-{}", generated_epoch()));
        let stable = root.join("main");
        let backup = root.join("backup");
        std::fs::create_dir_all(&stable).expect("stable");
        let original = workspace_identity(&stable).expect("original identity");

        std::fs::rename(&stable, &backup).expect("move original");
        std::fs::create_dir_all(&stable).expect("replacement");

        assert_ne!(workspace_identity(&stable), Some(original));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn worker_refuses_prompt_with_unacknowledged_uncertainty_or_stale_epoch_before_acp() {
        let (shared, _notify_rx) = shared();
        shared.snapshot.lock().uncertain_effect = Some(crate::runtime_wire::UncertainEffect {
            method: "process/terminate".into(),
            sequence: 42,
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);

        // Unacknowledged sequence (0 < 42) -> refused BEFORE ACP delivery!
        let ack = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::Prompt {
                command_id: "cmd-unack".into(),
                turn_id: "t-1".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                cmid: Some("c-1".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: Some(0),
            },
        );
        assert!(matches!(
            ack,
            Frame::CommandAck {
                accepted: false,
                ..
            }
        ));
        assert!(rx.try_recv().is_err());

        // Stale worker epoch -> refused BEFORE ACP delivery even when sequence is acknowledged!
        let ack_epoch = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::Prompt {
                command_id: "cmd-stale-epoch".into(),
                turn_id: "t-2".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                cmid: Some("c-2".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: Some("other-epoch".into()),
                acknowledged_uncertain_sequence: Some(42),
            },
        );
        assert!(matches!(
            ack_epoch,
            Frame::CommandAck {
                accepted: false,
                ..
            }
        ));
        assert!(rx.try_recv().is_err());

        // Matching epoch + acknowledged sequence -> accepted and forwarded to ACP!
        let ack_ok = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::Prompt {
                command_id: "cmd-ok".into(),
                turn_id: "t-3".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                cmid: Some("c-3".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: Some(shared.worker_epoch.clone()),
                acknowledged_uncertain_sequence: Some(42),
            },
        );
        assert!(matches!(ack_ok, Frame::CommandAck { accepted: true, .. }));
        assert!(rx.try_recv().is_ok());

        // Same-worker duplicate returns original acceptance even if uncertainty advances later.
        shared.snapshot.lock().uncertain_effect = Some(crate::runtime_wire::UncertainEffect {
            method: "process/terminate".into(),
            sequence: 99,
        });
        let ack_dup = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::Prompt {
                command_id: "cmd-ok".into(),
                turn_id: "t-3".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                cmid: Some("c-3".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: Some(shared.worker_epoch.clone()),
                acknowledged_uncertain_sequence: Some(42),
            },
        );
        assert!(matches!(ack_dup, Frame::CommandAck { accepted: true, .. }));
        assert!(rx.try_recv().is_err());

        // Legacy hop (`acknowledged_uncertain_sequence: None`) does not lock out owner.
        let ack_legacy = handle_command(
            &shared,
            &mut cmd_tx,
            WorkerCommand::Prompt {
                command_id: "cmd-legacy".into(),
                turn_id: "t-4".into(),
                content: vec![serde_json::json!({"type": "text", "text": "legacy"})],
                cmid: Some("c-4".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        assert!(matches!(
            ack_legacy,
            Frame::CommandAck { accepted: true, .. }
        ));
        assert!(rx.try_recv().is_ok());
    }

    #[tokio::test]
    async fn publisher_guard_drop_after_last_ack_wakes_and_completes_crashed_drain() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (shared, mut notify_rx) = shared();
        let epoch = shared.worker_epoch.clone();
        shared.snapshot.lock().state = WorkerState::Crashed;
        let publisher_guard = shared.crashed_drain.enter_event_publisher(&shared);
        let (tx, mut cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);
        let (done_tx, mut done_rx) = mpsc::channel(1);

        let shared_run = Arc::clone(&shared);
        let run_task = tokio::spawn(async move {
            let stream = UnixStream::connect(&socket).await.unwrap();
            let mut sigterm = None;
            let mut deadline = None;
            connected(
                stream,
                shared_run,
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm,
                &mut deadline,
            )
            .await
        });

        let (server, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = server.into_split();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame::Hello { .. })
        ));
        write_frame(
            &mut writer,
            &Frame::Welcome {
                protocol: PROTOCOL_VERSION,
                controller_epoch: 1,
                workers: Vec::new(),
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame::Snapshot { .. })
        ));

        write_frame(
            &mut writer,
            &Frame::WorkerCommand {
                session_id: shared.session_id.clone(),
                command: WorkerCommand::DrainCrashed {
                    command_id: "dc-pub-wake".into(),
                    worker_epoch: epoch.clone(),
                    acknowledged_uncertain_sequence: 0,
                },
            },
        )
        .await
        .unwrap();
        let ack = loop {
            match read_frame(&mut reader).await.unwrap() {
                Some(Frame::Heartbeat) => continue,
                other => break other,
            }
        };
        assert!(matches!(
            ack,
            Some(Frame::CommandAck {
                accepted: true,
                ref command_id,
                ..
            }) if command_id == "dc-pub-wake"
        ));
        assert!(matches!(cmd_rx.recv().await, Some(AgentCommand::Cancel)));

        // ACP settles cleanly while publisher_guard is still held and outbox is empty.
        done_tx.send(true).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        // Dropping publisher_guard sends Some(()) on notify_rx with no further Ack.
        drop(publisher_guard);

        let completed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match read_frame(&mut reader).await.unwrap() {
                    Some(frame @ Frame::CrashedDrainCompleted { .. }) => break frame,
                    Some(Frame::Snapshot { .. } | Frame::Heartbeat) => continue,
                    other => {
                        panic!(
                            "unexpected frame while waiting for CrashedDrainCompleted: {other:?}"
                        )
                    }
                }
            }
        })
        .await
        .expect("worker must wake on publisher guard drop and emit CrashedDrainCompleted");
        assert!(matches!(
            completed,
            Frame::CrashedDrainCompleted {
                ref worker_epoch,
                command_id: Some(ref cid),
                ..
            } if worker_epoch == &epoch && cid == "dc-pub-wake"
        ));
        assert!(matches!(
            run_task.await.unwrap().unwrap(),
            ConnectedExit::WorkerDrained
        ));
    }

    #[tokio::test]
    async fn acp_error_during_crashed_drain_exits_without_clean_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (shared, mut notify_rx) = shared();
        let epoch = shared.worker_epoch.clone();
        {
            let mut snap = shared.snapshot.lock();
            snap.state = WorkerState::Crashed;
            snap.exit_detail = Some("initial crash".into());
        }

        let (cmd_tx_raw, mut cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(cmd_tx_raw);
        let (done_tx, mut done_rx) = mpsc::channel(1);

        let shared_for_run = Arc::clone(&shared);
        let run_task = tokio::spawn(async move {
            let worker_stream = UnixStream::connect(&socket).await.unwrap();
            let mut sigterm_rx = None;
            let mut shutdown_deadline = None;
            connected(
                worker_stream,
                shared_for_run,
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm_rx,
                &mut shutdown_deadline,
            )
            .await
        });

        let (broker_stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = broker_stream.into_split();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame::Hello { .. })
        ));
        write_frame(
            &mut writer,
            &Frame::Welcome {
                protocol: PROTOCOL_VERSION,
                controller_epoch: 1,
                workers: Vec::new(),
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame::Snapshot { .. })
        ));

        write_frame(
            &mut writer,
            &Frame::WorkerCommand {
                session_id: shared.session_id.clone(),
                command: WorkerCommand::DrainCrashed {
                    command_id: "dc-acp-err".into(),
                    worker_epoch: epoch.clone(),
                    acknowledged_uncertain_sequence: 0,
                },
            },
        )
        .await
        .unwrap();
        let ack = loop {
            match read_frame(&mut reader).await.unwrap() {
                Some(Frame::Heartbeat) => continue,
                other => break other,
            }
        };
        assert!(
            matches!(
                ack,
                Some(Frame::CommandAck {
                    accepted: true,
                    ref command_id,
                    ..
                }) if command_id == "dc-acp-err"
            ),
            "expected accepted CommandAck, got {ack:?}"
        );
        assert!(matches!(cmd_rx.recv().await, Some(AgentCommand::Cancel)));

        // Simulate ACP returning an error (`settled_cleanly = false`).
        done_tx.send(false).await.unwrap();

        let exit = tokio::time::timeout(std::time::Duration::from_secs(2), run_task)
            .await
            .expect("worker must exit after ACP error settlement")
            .unwrap()
            .unwrap();
        assert!(matches!(exit, ConnectedExit::WorkerDrained));

        // Broker must NOT have received a clean `CrashedDrainCompleted` receipt.
        loop {
            match read_frame(&mut reader).await.unwrap() {
                None => break,
                Some(Frame::CrashedDrainCompleted { .. }) => {
                    panic!("ACP error must never emit clean CrashedDrainCompleted receipt (R20-M3)")
                }
                Some(_) => continue,
            }
        }
    }

    #[tokio::test]
    async fn accepted_prompt_publishes_snapshot_with_pending_count_before_command_ack() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (shared, mut notify_rx) = shared();
        shared.snapshot.lock().state = WorkerState::Running;
        let (tx, mut cmd_rx) = mpsc::unbounded_channel();
        let mut cmd_tx = Some(tx);
        let (_done_tx, mut done_rx) = mpsc::channel(1);

        let worker_shared = Arc::clone(&shared);
        let worker_task = tokio::spawn(async move {
            let stream = UnixStream::connect(&socket).await.unwrap();
            let mut sigterm = None;
            let mut deadline = None;
            connected(
                stream,
                worker_shared,
                &mut cmd_tx,
                &mut notify_rx,
                &mut done_rx,
                &mut sigterm,
                &mut deadline,
            )
            .await
        });

        let (broker_stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = broker_stream.into_split();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame::Hello { .. })
        ));
        write_frame(
            &mut writer,
            &Frame::Welcome {
                protocol: PROTOCOL_VERSION,
                controller_epoch: 1,
                workers: Vec::new(),
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame::Snapshot { .. })
        ));

        write_frame(
            &mut writer,
            &Frame::WorkerCommand {
                session_id: shared.session_id.clone(),
                command: WorkerCommand::Prompt {
                    command_id: "cmd-r4-3".into(),
                    turn_id: "turn-r4-3".into(),
                    content: vec![serde_json::json!({"type": "text", "text": "hello"})],
                    cmid: Some("cmid-r4-3".into()),
                    trace: None,
                    echo_artifacts: false,
                    observe_subagents: false,
                    expected_worker_epoch: None,
                    acknowledged_uncertain_sequence: None,
                },
            },
        )
        .await
        .unwrap();

        let first = loop {
            match read_frame(&mut reader).await.unwrap() {
                Some(Frame::Heartbeat) => continue,
                other => break other,
            }
        };
        assert!(
            matches!(
                first,
                Some(Frame::Snapshot { ref worker })
                    if worker.pending_prompt_count == 1 && worker.owns_in_flight_turn()
            ),
            "R4-#3: worker must send Frame::Snapshot with pending_prompt_count == 1 before CommandAck; got {first:?}"
        );
        let second = loop {
            match read_frame(&mut reader).await.unwrap() {
                Some(Frame::Heartbeat) => continue,
                other => break other,
            }
        };
        assert!(
            matches!(
                second,
                Some(Frame::CommandAck {
                    ref command_id,
                    accepted: true,
                    ..
                }) if command_id == "cmd-r4-3"
            ),
            "expected accepted CommandAck after Snapshot, got {second:?}"
        );
        assert!(cmd_rx.try_recv().is_ok());
        drop(writer);
        drop(reader);
        let _ = worker_task.await;
    }

    #[tokio::test]
    async fn r5_h3_deferred_terminal_status_publishes_after_turn_ended_before_settlement_done() {
        let (shared, _notify_rx) = crate::worker::shared();
        let sink = RemoteSink {
            shared: Arc::clone(&shared),
        };
        sink.begin_turn("sess-1", "turn-h3", "cmd-h3", None)
            .expect("begin turn");
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let ended = RuntimeEvent::TurnEnded {
            turn_id: "turn-h3".into(),
            stop_reason: "end_turn".into(),
            usage: None,
        };
        sink.spawn_deferred_turn_ended(
            ended,
            async move {
                let _ = release_rx.await;
            },
            |fut| {
                tokio::spawn(fut);
            },
        );
        // ACP publishes terminal Running + recoverable detail while ledger settlement is pending.
        sink.set_status(
            "sess-1",
            Status::Running,
            Some("Antigravity backend error (500)".into()),
        );
        {
            let outbox = shared.outbox.lock();
            assert!(
                !outbox.values().any(|e| matches!(
                    e,
                    RuntimeEvent::Status { .. } | RuntimeEvent::TurnEnded { .. }
                )),
                "R5-H3: neither Status nor TurnEnded may publish before ledger settlement completes"
            );
        }
        let mut settled_rx = sink
            .prior_turn_settlement("sess-1")
            .expect("pending settlement receiver");
        assert!(!*settled_rx.borrow());

        let _ = release_tx.send(());
        settled_rx.changed().await.expect("settlement completes");
        assert!(*settled_rx.borrow());

        let events: Vec<RuntimeEvent> = shared.outbox.lock().values().cloned().collect();
        let ended_idx = events
            .iter()
            .position(
                |e| matches!(e, RuntimeEvent::TurnEnded { turn_id, .. } if turn_id == "turn-h3"),
            )
            .expect("TurnEnded emitted");
        let status_idx = events
            .iter()
            .position(|e| {
                matches!(
                    e,
                    RuntimeEvent::Status {
                        state: WorkerState::Running,
                        detail: Some(d),
                    } if d == "Antigravity backend error (500)"
                )
            })
            .expect("deferred Running status + detail emitted");
        assert!(
            status_idx > ended_idx,
            "R5-H3: terminal Status must publish strictly AFTER TurnEnded"
        );
    }

    #[tokio::test]
    async fn r5_m8_pre_start_prompt_retirement_flushes_sequenced_snapshot() {
        let (shared, mut notify_rx) = crate::worker::shared();
        shared.note_accepted_unstarted_prompt("cmd-cancel");
        assert_eq!(shared.snapshot().pending_prompt_count, 1);

        shared.retire_accepted_unstarted_prompt("cmd-cancel");
        assert_eq!(shared.snapshot().pending_prompt_count, 0);
        assert!(notify_rx.try_recv().is_ok());

        let (mut client, mut server) = tokio::io::duplex(4096);
        let mut last_sent = 0;
        send_outbox(&shared, &mut client, &mut last_sent)
            .await
            .expect("send outbox");
        let frame = read_frame(&mut server)
            .await
            .expect("read frame")
            .expect("snapshot frame");
        assert!(
            matches!(
                frame,
                Frame::Snapshot { ref worker } if worker.pending_prompt_count == 0
            ),
            "R5-M8: pre-start retirement must flush a sequenced Snapshot clearing pending_prompt_count; got {frame:?}"
        );
    }
}
