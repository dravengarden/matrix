//! Target Machine Stage 4 workflow runner & RPC relay (`Machine 60+`,
//! `docs/antigravity-stage4-run-workflow-design.md`).
//!
//! Runs each Python workflow inside its own transient systemd user service
//! (`cowboy-wf-<ns_tag>-<workflow_id>.service`) in `cowboy-background.slice`
//! using Stage 1's mandatory `task/` sub-cgroup, host-side pre-exec mount
//! verification, read-only `/tmp/cowboy-wf/{inputs,bridge,lease}` bind mounts,
//! and in-unit relative lease deadline self-fencing.

pub mod bridge;
mod probe;
pub mod storage;

#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use parking_lot::Mutex;
use serde::Deserialize;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc};

use crate::background_commands::storage::{
    ExtraRoMount, RunnerResultV1, RunnerSpecV1, SCHEMA_VERSION, sanitize_str, write_atomic_json,
};
use crate::background_commands::systemd::{UnitState, query_unit_state, start_unit, stop_unit};
use crate::background_commands::{SessionView, TargetContext, validate};
use crate::machine_protocol::MachineEvent;
use crate::machine_protocol::background_command::Scope;
use crate::machine_protocol::background_command::TerminalStatus as BgTerminalStatus;
use crate::machine_protocol::workflow::{
    Capability, Command, DEFAULT_LEASE_TTL_MS, MAX_ARGS_JSON_BYTES, MAX_DESCRIPTION_BYTES,
    MAX_INLINE_SCRIPT_BYTES, ReconcileEntry, Response, RpcResponse, TerminalReport, TerminalStatus,
    valid_workflow_id,
};
use bridge::{PendingRpcMap, WorkflowBridge};
use storage::{
    CONTAINER_BRIDGE_DIR, CONTAINER_INPUTS_DIR, CONTAINER_LEASE_DIR, ClaimKind, WorkflowManifestV1,
    WorkflowStore, unix_ms, workflow_unit_name,
};

/// Default Machine-wide concurrent workflow cap matching design §2.6.
pub const DEFAULT_MAX_CONCURRENT_WORKFLOWS: u16 = 4;
const ERROR_SENTINEL: &str = "__COWBOY_WF_ERROR__:";

#[derive(Debug, Clone)]
pub struct ManagerConfig {
    pub state_dir: PathBuf,
    pub service_id: String,
    pub machine_id: String,
    pub machine_tmpdir: PathBuf,
    pub gate_slots_dir: PathBuf,
    pub external_sockets: Vec<PathBuf>,
    pub extra_environment: Vec<String>,
    pub max_concurrent: u16,
    pub runner_binary: PathBuf,
}

struct LiveWorkflow {
    bridge: Option<WorkflowBridge>,
    terminal_notify: Arc<Notify>,
}

struct LiveState {
    jobs: HashMap<String, LiveWorkflow>,
    reserved: HashSet<String>,
}

/// Target Machine workflow runner manager.
pub struct Manager {
    config: ManagerConfig,
    store: WorkflowStore,
    capability: Mutex<Capability>,
    python_path: Mutex<Option<PathBuf>>,
    live: Mutex<LiveState>,
    id_locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    pending_rpcs: PendingRpcMap,
    loops_started: AtomicBool,
    events_tx: Arc<Mutex<Option<mpsc::UnboundedSender<MachineEvent>>>>,
}

impl Manager {
    pub fn new(config: ManagerConfig) -> Result<Arc<Self>> {
        let store = WorkflowStore::open(&config.state_dir, &config.service_id, &config.machine_id)?;
        let cap = Capability {
            ready: false,
            max_concurrent: config.max_concurrent,
            python_version: None,
            detail: Some("workflow self-probe pending".to_owned()),
            worker_policy_supported: false,
        };
        Ok(Arc::new(Self {
            config,
            store,
            capability: Mutex::new(cap),
            python_path: Mutex::new(None),
            live: Mutex::new(LiveState {
                jobs: HashMap::new(),
                reserved: HashSet::new(),
            }),
            id_locks: Mutex::new(HashMap::new()),
            pending_rpcs: Arc::new(Mutex::new(HashMap::new())),
            loops_started: AtomicBool::new(false),
            events_tx: Arc::new(Mutex::new(None)),
        }))
    }

    pub fn from_machine_cli(
        state_dir: PathBuf,
        service_id: Option<String>,
        machine_id: String,
        sockets: impl IntoIterator<Item = Option<PathBuf>>,
        extra_environment: Vec<String>,
    ) -> Result<Arc<Self>> {
        let external_sockets = sockets.into_iter().flatten().collect();
        let runner_binary =
            std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cowboy-machine"));
        Self::new(ManagerConfig {
            state_dir,
            service_id: service_id.unwrap_or_else(|| "unassigned".to_owned()),
            machine_id,
            machine_tmpdir: crate::background_commands::ManagerConfig::default_tmpdir(),
            gate_slots_dir: PathBuf::from("/tmp/cowboy-gate-slots"),
            external_sockets,
            extra_environment,
            max_concurrent: DEFAULT_MAX_CONCURRENT_WORKFLOWS,
            runner_binary,
        })
    }

    #[must_use]
    pub fn capability(&self) -> Capability {
        self.capability.lock().clone()
    }

    /// Update whether this Machine's active worker binary supports
    /// `--workflow-agent-policy` and advertise the change to the Controller.
    pub fn set_worker_policy_supported(&self, supported: bool) {
        let updated = {
            let mut cap = self.capability.lock();
            if cap.worker_policy_supported == supported {
                return;
            }
            cap.worker_policy_supported = supported;
            cap.clone()
        };
        self.emit_event(MachineEvent::WorkflowCapability {
            capability: updated,
            observed_at_ms: unix_ms(),
        });
    }

    fn emit_event(&self, event: MachineEvent) {
        if let Some(tx) = self.events_tx.lock().as_ref() {
            let _ = tx.send(event);
        }
    }

    fn lock_for(&self, workflow_id: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self.id_locks.lock();
        Arc::clone(
            map.entry(workflow_id.to_owned())
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        )
    }

    fn try_reserve_slot(&self, workflow_id: &str) -> bool {
        let mut live = self.live.lock();
        if live.jobs.contains_key(workflow_id) || live.reserved.contains(workflow_id) {
            return true;
        }
        if live.jobs.len() + live.reserved.len() >= usize::from(self.config.max_concurrent) {
            return false;
        }
        live.reserved.insert(workflow_id.to_owned());
        true
    }

    fn release_reserved_slot(&self, workflow_id: &str) {
        self.live.lock().reserved.remove(workflow_id);
    }

    /// Attach a Controller connection speaking Machine 60+.
    pub fn attach_controller_connection(
        self: &Arc<Self>,
        protocol: u16,
        events: &mpsc::UnboundedSender<MachineEvent>,
    ) {
        if protocol < crate::machine_protocol::WORKFLOWS_PROTOCOL_VERSION {
            return;
        }
        *self.events_tx.lock() = Some(events.clone());
        bridge::fail_pending_rpcs_on_disconnect(&self.pending_rpcs);
        let _ = events.send(MachineEvent::WorkflowCapability {
            capability: self.capability(),
            observed_at_ms: unix_ms(),
        });
        if self.loops_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            mgr.recover_on_startup().await;
            mgr.self_probe_loop().await;
        });
    }

    async fn recover_on_startup(self: &Arc<Self>) {
        let Ok(manifests) = self.store.list_manifests() else {
            return;
        };
        for mut manifest in manifests {
            if manifest
                .terminal
                .as_ref()
                .is_some_and(|t| t.cleanup_confirmed)
            {
                continue;
            }
            let wf_id = manifest.workflow_id.clone();
            let state = query_unit_state(&manifest.unit_name).await;
            if matches!(state, Ok(UnitState::Active) | Err(_)) {
                let socket_path = match self.store.bridge_socket_path(&wf_id) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                let bridge = WorkflowBridge::start(
                    &manifest.bridge_dir,
                    socket_path,
                    wf_id.clone(),
                    manifest.run_incarnation.clone(),
                    manifest.rpc_token.clone(),
                    manifest.unit_name.clone(),
                    Arc::clone(&self.pending_rpcs),
                    Arc::clone(&self.events_tx),
                    None,
                )
                .ok();
                let notify = Arc::new(Notify::new());
                self.live.lock().jobs.insert(
                    wf_id.clone(),
                    LiveWorkflow {
                        bridge,
                        terminal_notify: Arc::clone(&notify),
                    },
                );
                let mgr = Arc::clone(self);
                tokio::spawn(async move {
                    mgr.monitor_unit(wf_id).await;
                });
            } else if let Ok(st) = state {
                let report = self.import_terminal_report(&mut manifest, Some(st));
                let _ = self.store.write_manifest(&manifest);
                self.emit_event(MachineEvent::WorkflowTerminal {
                    report: Box::new(report),
                });
            }
        }
    }

    async fn self_probe_loop(self: &Arc<Self>) {
        let mut backoff = Duration::from_secs(2);
        let mut reported = None;
        loop {
            match self.run_self_probe().await {
                Ok((py_path, py_ver)) => {
                    tracing::info!(
                        python = %py_path.display(),
                        python_version = %py_ver,
                        max_concurrent = self.config.max_concurrent,
                        "workflow self-probe ready"
                    );
                    *self.python_path.lock() = Some(py_path);
                    let cap = {
                        let mut guard = self.capability.lock();
                        guard.ready = true;
                        guard.max_concurrent = self.config.max_concurrent;
                        guard.python_version = Some(py_ver);
                        guard.detail = None;
                        guard.clone()
                    };
                    self.emit_event(MachineEvent::WorkflowCapability {
                        capability: cap,
                        observed_at_ms: unix_ms(),
                    });
                    return;
                }
                Err(err) => {
                    let detail = sanitize_str(&format!("{err:#}"));
                    if crate::background_commands::first_report(&mut reported, &detail) {
                        tracing::warn!(
                            error = %detail,
                            backoff_secs = backoff.as_secs(),
                            "workflow self-probe failed; retrying"
                        );
                    }
                    let cap = {
                        let mut guard = self.capability.lock();
                        guard.ready = false;
                        guard.max_concurrent = self.config.max_concurrent;
                        guard.python_version = None;
                        guard.detail = Some(detail);
                        guard.clone()
                    };
                    self.emit_event(MachineEvent::WorkflowCapability {
                        capability: cap,
                        observed_at_ms: unix_ms(),
                    });
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
            }
        }
    }

    /// Handle one `MachineCommand::Workflow`.
    pub async fn handle_command(
        self: &Arc<Self>,
        command: Command,
        target: Option<TargetContext>,
    ) -> Response {
        match command {
            Command::Start {
                workflow_id,
                run_incarnation,
                session_id,
                account_id,
                workspace_root,
                source_path,
                cwd,
                script,
                script_path,
                args_json,
                description,
                workspaces,
                conversation_id,
                step_index,
                timeout_ms,
                lease_ttl_ms,
            } => {
                self.handle_start(
                    StartArgs {
                        workflow_id,
                        run_incarnation,
                        session_id,
                        account_id,
                        workspace_root,
                        source_path,
                        cwd,
                        script,
                        script_path,
                        args_json,
                        description,
                        workspaces,
                        conversation_id,
                        step_index,
                        timeout_ms,
                        lease_ttl_ms,
                    },
                    target,
                )
                .await
            }
            Command::Stop { workflow_id, .. } => self.handle_stop(&workflow_id).await,
            Command::StopScope { scope, .. } => self.handle_stop_scope(scope).await,
            Command::Reconcile {
                expected_ids,
                include_all_manifests,
            } => {
                self.handle_reconcile(expected_ids, include_all_manifests)
                    .await
            }
            Command::Purge { workflow_id } => self.handle_purge(&workflow_id).await,
            Command::HeartbeatLease {
                workflow_id,
                run_incarnation,
                lease_ttl_ms,
            } => {
                self.handle_heartbeat_lease(&workflow_id, &run_incarnation, lease_ttl_ms)
                    .await
            }
            Command::RpcReply {
                workflow_id,
                run_incarnation,
                rpc_id,
                response,
            } => {
                if let Some(waiters) =
                    self.pending_rpcs
                        .lock()
                        .remove(&(workflow_id, run_incarnation, rpc_id))
                {
                    for tx in waiters {
                        let _ = tx.send((*response).clone());
                    }
                }
                Response::Ack
            }
        }
    }

    fn validate_start_preconditions(
        &self,
        args: &StartArgs,
        target: Option<TargetContext>,
    ) -> std::result::Result<(PathBuf, TargetContext), Response> {
        if !valid_workflow_id(&args.workflow_id) {
            return Err(refused(
                "invalid_workflow_id",
                "workflow_id format is invalid",
            ));
        }
        if args.description.len() > MAX_DESCRIPTION_BYTES {
            return Err(refused(
                "description_too_large",
                "description exceeds 512 B",
            ));
        }
        if args.args_json.len() > MAX_ARGS_JSON_BYTES {
            return Err(refused("args_too_large", "args_json exceeds 256 KiB"));
        }
        let cap = self.capability();
        if !cap.ready {
            return Err(refused(
                "workflows_unavailable",
                cap.detail
                    .as_deref()
                    .unwrap_or("Target Machine workflow runner is not ready"),
            ));
        }
        let Some(py_path) = self.python_path.lock().clone() else {
            return Err(refused(
                "workflows_unavailable",
                "python3 path not initialized",
            ));
        };
        let Some(target) = target else {
            return Err(refused(
                "workspace_context_missing",
                "Target workspace context missing",
            ));
        };
        if let Err(reason) = &target.view {
            return Err(refused("isolation_unavailable", reason));
        }
        Ok((py_path, target))
    }

    fn validate_and_claim_workflow(
        &self,
        args: &StartArgs,
        target: &TargetContext,
    ) -> std::result::Result<(validate::VerifiedWorkspace, Option<String>, i64), Response> {
        let verified = validate::validate_workspace_and_cwd(
            &self.config.state_dir,
            target.bound_workspace.clone(),
            &target.registered_workspaces,
            &target.worktree_roots,
            &args.workspace_root,
            args.source_path.as_deref(),
            args.cwd.as_deref(),
        )
        .map_err(|err| refused("invalid_cwd", &format!("{err:#}")))?;

        let inline_script = match (&args.script, &args.script_path) {
            (Some(inline), None) => {
                if inline.len() > MAX_INLINE_SCRIPT_BYTES {
                    return Err(refused("script_too_large", "inline script exceeds 256 KiB"));
                }
                Some(inline.clone())
            }
            (None, Some(path_str)) => {
                // Never read ScriptPath in the resident host daemon before
                // containment: runtime.py opens, verifies workspace bounds, and
                // size-bounds ScriptPath strictly inside the confined namespace.
                if path_str.trim().is_empty() || path_str.len() > 4096 || path_str.contains('\0') {
                    return Err(refused("invalid_script_path", "script_path is invalid"));
                }
                None
            }
            _ => {
                return Err(refused(
                    "invalid_script",
                    "exactly one of script or script_path must be set",
                ));
            }
        };

        if let Ok(Some(existing)) = self.store.read_claim(&args.workflow_id) {
            return Err(match existing.kind {
                ClaimKind::Tombstone => refused(
                    "workflow_tombstoned",
                    "workflow_id was stopped before start and is tombstoned",
                ),
                ClaimKind::Purged => refused("workflow_purged", "workflow_id was already purged"),
                ClaimKind::Active => {
                    if let Ok(Some(m)) = self.store.read_manifest(&args.workflow_id) {
                        Response::Started {
                            workflow_id: m.workflow_id,
                            run_incarnation: m.run_incarnation,
                            started_at_ms: m.started_at_ms,
                            cwd: verified.cwd.display().to_string(),
                        }
                    } else {
                        refused("workflow_exists", "workflow_id already claimed")
                    }
                }
            });
        }

        if !self.try_reserve_slot(&args.workflow_id) {
            return Err(refused(
                "machine_workflow_limit",
                "Target Machine concurrent workflow limit reached",
            ));
        }

        let now = unix_ms();
        match self
            .store
            .try_claim(&args.workflow_id, ClaimKind::Active, now)
        {
            Ok(true) => Ok((verified, inline_script, now)),
            Ok(false) => {
                self.release_reserved_slot(&args.workflow_id);
                Err(refused(
                    "workflow_exists",
                    "workflow_id already claimed concurrently",
                ))
            }
            Err(err) => {
                self.release_reserved_slot(&args.workflow_id);
                Err(refused("storage_error", &format!("{err:#}")))
            }
        }
    }

    async fn handle_start(
        self: &Arc<Self>,
        args: StartArgs,
        target: Option<TargetContext>,
    ) -> Response {
        let (py_path, target) = match self.validate_start_preconditions(&args, target) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let id_lock = self.lock_for(&args.workflow_id);
        let _guard = id_lock.lock().await;
        let (verified, inline_script, now) = match self.validate_and_claim_workflow(&args, &target)
        {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        let env = match validate::build_environment(
            &self.config.extra_environment,
            target.storage_environment,
        ) {
            Ok(e) => e,
            Err(err) => {
                self.release_reserved_slot(&args.workflow_id);
                return refused("env_error", &format!("{err:#}"));
            }
        };

        let rpc_token = format!("wftok-{}", uuid::Uuid::new_v4().simple());
        let (
            inputs_dir,
            lease_file,
            lease_dir,
            bridge_dir,
            sock_path,
            out_path,
            res_path,
            spec_path,
            verified_path,
        ) = match self.prepare_workflow_start_files(
            &args,
            &verified,
            inline_script.as_deref(),
            &rpc_token,
        ) {
            Ok(paths) => paths,
            Err(err) => {
                self.release_reserved_slot(&args.workflow_id);
                return refused("storage_error", &format!("{err:#}"));
            }
        };

        let deadline_ms = now.saturating_add(i64::try_from(args.timeout_ms).unwrap_or(1_800_000));
        let unit = workflow_unit_name(self.store.namespace_tag(), &args.workflow_id);
        let bridge = match WorkflowBridge::start(
            &bridge_dir,
            sock_path,
            args.workflow_id.clone(),
            args.run_incarnation.clone(),
            rpc_token.clone(),
            unit.clone(),
            Arc::clone(&self.pending_rpcs),
            Arc::clone(&self.events_tx),
            None,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.release_reserved_slot(&args.workflow_id);
                return refused("bridge_error", &format!("{err:#}"));
            }
        };

        if let Err(resp) = self.write_workflow_spec_and_manifest(
            &args,
            &verified,
            &py_path,
            target.view.ok().flatten().as_ref(),
            env,
            now,
            deadline_ms,
            &unit,
            rpc_token,
            inputs_dir,
            lease_file,
            lease_dir,
            bridge_dir,
            out_path,
            res_path,
            &spec_path,
        ) {
            bridge.stop();
            self.release_reserved_slot(&args.workflow_id);
            return resp;
        }

        if let Err(err) = start_unit(&self.config.runner_binary, &unit, &spec_path).await {
            bridge.stop();
            self.release_reserved_slot(&args.workflow_id);
            let _ = self.store.remove_artifacts(&args.workflow_id);
            return refused("systemd_start_failed", &format!("{err:#}"));
        }

        if let Err((code, detail)) = self
            .await_pre_exec_verification(&unit, &verified_path)
            .await
        {
            return self
                .handle_post_start_verification_failure(&args, &unit, bridge, code, detail)
                .await;
        }

        self.register_live_workflow(&args.workflow_id, bridge);

        Response::Started {
            workflow_id: args.workflow_id,
            run_incarnation: args.run_incarnation,
            started_at_ms: now,
            cwd: verified.cwd.display().to_string(),
        }
    }

    #[allow(clippy::type_complexity)]
    fn prepare_workflow_start_files(
        &self,
        args: &StartArgs,
        verified: &validate::VerifiedWorkspace,
        inline_script: Option<&str>,
        rpc_token: &str,
    ) -> Result<(
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
        PathBuf,
    )> {
        let parsed_args: serde_json::Value =
            serde_json::from_str(&args.args_json).unwrap_or_else(|_| serde_json::json!({}));
        let workspaces_list = if args.workspaces.is_empty() {
            vec![verified.workspace_root.display().to_string()]
        } else {
            args.workspaces.clone()
        };
        let script_source_mode = if inline_script.is_some() {
            "inline"
        } else {
            "path"
        };
        let meta_json = serde_json::json!({
            "workflow_id": args.workflow_id,
            "run_incarnation": args.run_incarnation,
            "rpc_token": rpc_token,
            "args": parsed_args,
            "conversation_id": args.conversation_id,
            "step_index": args.step_index,
            "workspaces": workspaces_list,
            "workspace_root": verified.workspace_root.display().to_string(),
            "script_source_mode": script_source_mode,
            "script_path": args.script_path,
        });
        let lease_ttl = if args.lease_ttl_ms == 0 {
            DEFAULT_LEASE_TTL_MS
        } else {
            args.lease_ttl_ms
        };
        let inputs_dir = self
            .store
            .write_inputs(&args.workflow_id, inline_script, &meta_json)?;
        let lease_file = self
            .store
            .write_lease_deadline(&args.workflow_id, lease_ttl)?;
        let lease_dir = self.store.lease_dir(&args.workflow_id)?;
        let bridge_dir = self.store.bridge_dir(&args.workflow_id)?;
        let sock_path = self.store.bridge_socket_path(&args.workflow_id)?;
        let out_path = self.store.output_path(&args.workflow_id)?;
        let res_path = self.store.result_path(&args.workflow_id)?;
        let spec_path = self.store.spec_path(&args.workflow_id)?;
        let verified_path = self.store.verified_path(&args.workflow_id)?;
        Ok((
            inputs_dir,
            lease_file,
            lease_dir,
            bridge_dir,
            sock_path,
            out_path,
            res_path,
            spec_path,
            verified_path,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn write_workflow_spec_and_manifest(
        &self,
        args: &StartArgs,
        verified: &validate::VerifiedWorkspace,
        py_path: &Path,
        view: Option<&SessionView>,
        env: std::collections::BTreeMap<String, String>,
        now: i64,
        deadline_ms: i64,
        unit: &str,
        rpc_token: String,
        inputs_dir: PathBuf,
        lease_file: PathBuf,
        lease_dir: PathBuf,
        bridge_dir: PathBuf,
        out_path: PathBuf,
        res_path: PathBuf,
        spec_path: &Path,
    ) -> std::result::Result<(), Response> {
        let mut shell = py_path.to_path_buf();
        let mut argv = vec![
            py_path.to_string_lossy().into_owned(),
            "-u".to_owned(),
            format!("{CONTAINER_INPUTS_DIR}/runtime.py"),
        ];
        if let Some(view) = view {
            argv = view
                .wrap(&verified.cwd, argv)
                .map_err(|err| refused("isolation_unavailable", &format!("{err:#}")))?;
            shell.clone_from(&view.sandbox);
        }
        let spec = RunnerSpecV1 {
            schema: SCHEMA_VERSION,
            command_id: args.workflow_id.clone(),
            session_id: args.session_id.clone(),
            account_id: args.account_id.clone(),
            workspace_root: verified.workspace_root.clone(),
            source_path: verified.source_path.clone(),
            cwd: verified.cwd.clone(),
            shell,
            command: String::new(),
            environment: env,
            deadline_ms,
            state_dir: self.config.state_dir.clone(),
            machine_tmpdir: self.config.machine_tmpdir.clone(),
            gate_slots_dir: self.config.gate_slots_dir.clone(),
            external_sockets: self.config.external_sockets.clone(),
            output_path: out_path,
            result_path: res_path,
            test_cgroup_root: None,
            extra_ro_mounts: vec![
                ExtraRoMount {
                    host_dir: inputs_dir,
                    target_dir: PathBuf::from(CONTAINER_INPUTS_DIR),
                },
                ExtraRoMount {
                    host_dir: bridge_dir.clone(),
                    target_dir: PathBuf::from(CONTAINER_BRIDGE_DIR),
                },
                ExtraRoMount {
                    host_dir: lease_dir,
                    target_dir: PathBuf::from(CONTAINER_LEASE_DIR),
                },
            ],
            argv_override: Some(argv),
            lease_file: Some(lease_file.clone()),
        };
        if let Err(err) = write_atomic_json(spec_path, &spec) {
            return Err(refused("storage_error", &format!("{err:#}")));
        }
        let manifest = WorkflowManifestV1 {
            schema: SCHEMA_VERSION,
            workflow_id: args.workflow_id.clone(),
            run_incarnation: args.run_incarnation.clone(),
            session_id: args.session_id.clone(),
            account_id: args.account_id.clone(),
            rpc_token,
            unit_name: unit.to_owned(),
            bridge_dir,
            lease_file,
            created_at_ms: now,
            started_at_ms: now,
            deadline_ms,
            terminal: None,
        };
        if let Err(err) = self.store.write_manifest(&manifest) {
            return Err(refused("storage_error", &format!("{err:#}")));
        }
        Ok(())
    }

    async fn await_pre_exec_verification(
        &self,
        _unit: &str,
        verified_path: &Path,
    ) -> std::result::Result<(), (&'static str, String)> {
        let verify_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(bytes) = fs::read(verified_path) {
                let text = String::from_utf8_lossy(&bytes);
                if text == "ok" {
                    return Ok(());
                }
                return Err(("containment_verification_failed", text.trim().to_owned()));
            }
            if tokio::time::Instant::now() >= verify_deadline {
                return Err((
                    "containment_verification_timeout",
                    "timed out awaiting workflow pre-exec containment verification".to_owned(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn handle_post_start_verification_failure(
        self: &Arc<Self>,
        args: &StartArgs,
        unit: &str,
        bridge: WorkflowBridge,
        code: &'static str,
        detail: String,
    ) -> Response {
        // `start_unit` already succeeded, so never return a pre-start Refused
        // that lets Controller assume cleanup is confirmed without positive proof.
        let stop_res = stop_unit(unit).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let observed_state: Option<UnitState> = loop {
            match query_unit_state(unit).await {
                Ok(st) if st != UnitState::Active => break Some(st),
                Ok(st) => {
                    if tokio::time::Instant::now() >= deadline {
                        break Some(st);
                    }
                }
                Err(_) => {
                    if tokio::time::Instant::now() >= deadline {
                        break None;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let positive_inactive = matches!(observed_state, Some(st) if st != UnitState::Active)
            && (stop_res.is_ok()
                || matches!(
                    observed_state,
                    Some(UnitState::Inactive | UnitState::FailedOther | UnitState::FailedOom)
                ));
        if positive_inactive {
            bridge.stop();
            self.release_reserved_slot(&args.workflow_id);
            let report = TerminalReport {
                workflow_id: args.workflow_id.clone(),
                run_incarnation: args.run_incarnation.clone(),
                session_id: args.session_id.clone(),
                status: TerminalStatus::Failed,
                exit_code: None,
                reason: Some(code.to_owned()),
                error_line: None,
                error_message: Some(format!("{code}: {detail}")),
                output_tail: String::new(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: unix_ms(),
                cleanup_confirmed: true,
            };
            if let Ok(Some(mut manifest)) = self.store.read_manifest(&args.workflow_id) {
                manifest.terminal = Some(report.clone());
                let _ = self.store.write_manifest(&manifest);
            }
            return Response::Stopped {
                workflow_id: args.workflow_id.clone(),
                cleanup_confirmed: true,
                terminal: Some(Box::new(report)),
            };
        }
        // Unit exit is unconfirmed: keep monitoring it so Target continues
        // tracking/stopping it and Controller routes through cancelling/Reconcile.
        self.register_live_workflow(&args.workflow_id, bridge);
        Response::Stopped {
            workflow_id: args.workflow_id.clone(),
            cleanup_confirmed: false,
            terminal: None,
        }
    }

    fn register_live_workflow(self: &Arc<Self>, workflow_id: &str, bridge: WorkflowBridge) {
        let notify = Arc::new(Notify::new());
        {
            let mut live = self.live.lock();
            live.reserved.remove(workflow_id);
            live.jobs.insert(
                workflow_id.to_owned(),
                LiveWorkflow {
                    bridge: Some(bridge),
                    terminal_notify: notify,
                },
            );
        }
        let mgr = Arc::clone(self);
        let wf_id_bg = workflow_id.to_owned();
        tokio::spawn(async move {
            mgr.monitor_unit(wf_id_bg).await;
        });
    }

    async fn monitor_unit(self: &Arc<Self>, workflow_id: String) {
        let Some(unit_name) = self
            .store
            .read_manifest(&workflow_id)
            .ok()
            .flatten()
            .map(|m| m.unit_name)
        else {
            return;
        };
        let res_path = match self.store.result_path(&workflow_id) {
            Ok(p) => p,
            Err(_) => return,
        };
        loop {
            match query_unit_state(&unit_name).await {
                Ok(state) if state != UnitState::Active => break,
                _ if res_path.exists() => break,
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let id_lock = self.lock_for(&workflow_id);
        let _guard = id_lock.lock().await;
        let Ok(Some(mut manifest)) = self.store.read_manifest(&workflow_id) else {
            self.teardown_live_entry(&workflow_id);
            return;
        };
        if manifest
            .terminal
            .as_ref()
            .is_some_and(|t| t.cleanup_confirmed)
        {
            return;
        }
        let state = query_unit_state(&manifest.unit_name).await.ok();
        let report = self.import_terminal_report(&mut manifest, state);
        let _ = self.store.write_manifest(&manifest);
        self.teardown_live_entry(&workflow_id);
        self.emit_event(MachineEvent::WorkflowTerminal {
            report: Box::new(report),
        });
    }

    async fn handle_stop(&self, workflow_id: &str) -> Response {
        if !valid_workflow_id(workflow_id) {
            return refused("invalid_workflow_id", "workflow_id format is invalid");
        }
        let id_lock = self.lock_for(workflow_id);
        let _guard = id_lock.lock().await;

        let mut manifest = match self.store.read_manifest(workflow_id) {
            Ok(Some(m)) => m,
            Ok(None) => {
                // Stop-before-Start fence: atomically write Tombstone claim BEFORE
                // confirming cleanup so a racing late Start is always refused.
                if let Err(err) = self
                    .store
                    .try_claim(workflow_id, ClaimKind::Tombstone, unix_ms())
                {
                    return refused(
                        "storage_error",
                        &format!("writing tombstone failed: {err:#}"),
                    );
                }
                return Response::Stopped {
                    workflow_id: workflow_id.to_owned(),
                    cleanup_confirmed: true,
                    terminal: None,
                };
            }
            Err(err) => {
                return refused(
                    "storage_error",
                    &format!("reading manifest failed: {err:#}"),
                );
            }
        };

        if let Some(term) = manifest.terminal.clone()
            && term.cleanup_confirmed
        {
            self.teardown_live_entry(workflow_id);
            return Response::Stopped {
                workflow_id: workflow_id.to_owned(),
                cleanup_confirmed: true,
                terminal: Some(Box::new(term)),
            };
        }

        let stop_res = stop_unit(&manifest.unit_name).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let observed_state: Option<UnitState> = loop {
            match query_unit_state(&manifest.unit_name).await {
                Ok(st) if st != UnitState::Active => break Some(st),
                Ok(st) => {
                    if tokio::time::Instant::now() >= deadline {
                        break Some(st);
                    }
                }
                Err(_) => {
                    // Never substitute Inactive on query error/timeout; preserve uncertainty.
                    if tokio::time::Instant::now() >= deadline {
                        break None;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        // Positive proof requires an explicit non-Active query response.
        let positive_inactive = matches!(observed_state, Some(st) if st != UnitState::Active)
            && (stop_res.is_ok()
                || matches!(
                    observed_state,
                    Some(UnitState::Inactive | UnitState::FailedOther | UnitState::FailedOom)
                ));
        let mut report = self.import_terminal_report(&mut manifest, observed_state);
        report.cleanup_confirmed = positive_inactive;
        manifest.terminal = Some(report.clone());
        let _ = self.store.write_manifest(&manifest);
        self.teardown_live_entry(workflow_id);
        self.emit_event(MachineEvent::WorkflowTerminal {
            report: Box::new(report.clone()),
        });
        Response::Stopped {
            workflow_id: workflow_id.to_owned(),
            cleanup_confirmed: report.cleanup_confirmed,
            terminal: Some(Box::new(report)),
        }
    }

    async fn handle_stop_scope(&self, scope: Scope) -> Response {
        let manifests = match self.store.list_manifests() {
            Ok(m) => m,
            Err(err) => return refused("storage_error", &format!("{err:#}")),
        };
        let mut stopped_ids = Vec::new();
        let mut all_confirmed = true;
        for m in manifests {
            if m.terminal.as_ref().is_some_and(|t| t.cleanup_confirmed) {
                continue;
            }
            let matches = match &scope {
                Scope::Session(session_id) => m.session_id == *session_id,
                Scope::Account(account_id) => m.account_id == *account_id,
            };
            if !matches {
                continue;
            }
            match self.handle_stop(&m.workflow_id).await {
                Response::Stopped {
                    workflow_id,
                    cleanup_confirmed,
                    ..
                } => {
                    stopped_ids.push(workflow_id);
                    all_confirmed &= cleanup_confirmed;
                }
                _ => {
                    all_confirmed = false;
                }
            }
        }
        Response::ScopeStopped {
            stopped_ids,
            all_confirmed,
        }
    }

    async fn handle_reconcile(
        &self,
        expected_ids: Vec<String>,
        include_all_manifests: bool,
    ) -> Response {
        let mut entries = Vec::with_capacity(expected_ids.len());
        for wf_id in expected_ids {
            if !valid_workflow_id(&wf_id) {
                continue;
            }
            let id_lock = self.lock_for(&wf_id);
            let _guard = id_lock.lock().await;
            if let Some(entry) = self.reconcile_one(&wf_id).await {
                entries.push(entry);
            }
        }
        let mut all_manifests = Vec::new();
        if include_all_manifests && let Ok(manifests) = self.store.list_manifests() {
            for m in manifests {
                all_manifests.push(self.entry_for_manifest(&m).await);
            }
        }
        Response::Reconciled {
            entries,
            all_manifests,
        }
    }

    async fn reconcile_one(&self, workflow_id: &str) -> Option<ReconcileEntry> {
        match self.store.read_manifest(workflow_id) {
            Ok(Some(mut manifest)) => {
                if let Some(term) = manifest.terminal.clone()
                    && term.cleanup_confirmed
                {
                    return Some(ReconcileEntry::Terminal(Box::new(term)));
                }
                match query_unit_state(&manifest.unit_name).await {
                    Ok(UnitState::Active) | Err(_) => {
                        let output_total_bytes = self
                            .store
                            .output_path(workflow_id)
                            .ok()
                            .and_then(|p| fs::metadata(p).ok())
                            .map_or(0, |m| m.len());
                        Some(ReconcileEntry::Running {
                            workflow_id: manifest.workflow_id,
                            run_incarnation: manifest.run_incarnation,
                            session_id: manifest.session_id,
                            started_at_ms: manifest.started_at_ms,
                            output_total_bytes,
                        })
                    }
                    Ok(st) => {
                        let mut report = self.import_terminal_report(&mut manifest, Some(st));
                        report.cleanup_confirmed = true;
                        manifest.terminal = Some(report.clone());
                        let _ = self.store.write_manifest(&manifest);
                        self.teardown_live_entry(workflow_id);
                        Some(ReconcileEntry::Terminal(Box::new(report)))
                    }
                }
            }
            Ok(None) => {
                if self
                    .store
                    .try_claim(workflow_id, ClaimKind::Tombstone, unix_ms())
                    .is_ok()
                {
                    Some(ReconcileEntry::NotFoundTombstoned {
                        workflow_id: workflow_id.to_owned(),
                    })
                } else {
                    None
                }
            }
            Err(_) => None,
        }
    }

    async fn entry_for_manifest(&self, manifest: &WorkflowManifestV1) -> ReconcileEntry {
        if let Some(term) = &manifest.terminal
            && term.cleanup_confirmed
        {
            return ReconcileEntry::Terminal(Box::new(term.clone()));
        }
        match query_unit_state(&manifest.unit_name).await {
            Ok(UnitState::Active) | Err(_) => {
                let output_total_bytes = self
                    .store
                    .output_path(&manifest.workflow_id)
                    .ok()
                    .and_then(|p| fs::metadata(p).ok())
                    .map_or(0, |m| m.len());
                ReconcileEntry::Running {
                    workflow_id: manifest.workflow_id.clone(),
                    run_incarnation: manifest.run_incarnation.clone(),
                    session_id: manifest.session_id.clone(),
                    started_at_ms: manifest.started_at_ms,
                    output_total_bytes,
                }
            }
            Ok(st) => {
                let mut copy = manifest.clone();
                let mut report = self.import_terminal_report(&mut copy, Some(st));
                report.cleanup_confirmed = true;
                copy.terminal = Some(report.clone());
                let _ = self.store.write_manifest(&copy);
                ReconcileEntry::Terminal(Box::new(report))
            }
        }
    }

    async fn handle_purge(&self, workflow_id: &str) -> Response {
        if !valid_workflow_id(workflow_id) {
            return refused("invalid_workflow_id", "workflow_id format is invalid");
        }
        let id_lock = self.lock_for(workflow_id);
        let _guard = id_lock.lock().await;
        match self.store.read_manifest(workflow_id) {
            Ok(Some(m)) => {
                if !m.terminal.as_ref().is_some_and(|t| t.cleanup_confirmed) {
                    return refused(
                        "workflow_active",
                        "cannot purge a workflow whose cleanup is unconfirmed",
                    );
                }
            }
            Ok(None) => {}
            Err(err) => {
                return refused(
                    "storage_error",
                    &format!("reading manifest failed: {err:#}"),
                );
            }
        }
        self.teardown_live_entry(workflow_id);
        let _ = self.store.remove_artifacts(workflow_id);
        if let Err(err) =
            self.store
                .write_claim_overwrite(workflow_id, ClaimKind::Purged, unix_ms())
        {
            return refused(
                "storage_error",
                &format!("writing purge claim failed: {err:#}"),
            );
        }
        Response::Purged {
            workflow_id: workflow_id.to_owned(),
        }
    }

    async fn handle_heartbeat_lease(
        &self,
        workflow_id: &str,
        run_incarnation: &str,
        lease_ttl_ms: u64,
    ) -> Response {
        if !valid_workflow_id(workflow_id) {
            return refused("invalid_workflow_id", "workflow_id format is invalid");
        }
        let Ok(Some(manifest)) = self.store.read_manifest(workflow_id) else {
            return refused("workflow_not_found", "workflow manifest not found");
        };
        if manifest.run_incarnation != run_incarnation || manifest.terminal.is_some() {
            return refused("workflow_incarnation_mismatch", "workflow is not running");
        }
        let ttl = if lease_ttl_ms == 0 {
            DEFAULT_LEASE_TTL_MS
        } else {
            lease_ttl_ms
        };
        if let Err(err) = self.store.write_lease_deadline(workflow_id, ttl) {
            return refused("lease_write_failed", &format!("{err:#}"));
        }
        Response::LeaseRenewed {
            workflow_id: workflow_id.to_owned(),
        }
    }

    fn teardown_live_entry(&self, workflow_id: &str) {
        let removed = self.live.lock().jobs.remove(workflow_id);
        if let Some(mut live) = removed {
            live.terminal_notify.notify_waiters();
            if let Some(b) = live.bridge.take() {
                b.stop();
            }
        }
        // Fail any orphaned pending RPC waiters for this workflow.
        let mut pending = self.pending_rpcs.lock();
        let keys: Vec<bridge::PendingRpcKey> = pending
            .keys()
            .filter(|(wf, _, _)| wf == workflow_id)
            .cloned()
            .collect();
        for key in keys {
            if let Some(waiters) = pending.remove(&key) {
                for tx in waiters {
                    let _ = tx.send(RpcResponse::Error {
                        code: "workflow_stopped".to_owned(),
                        message: "workflow terminated".to_owned(),
                        denied: false,
                    });
                }
            }
        }
    }

    fn import_terminal_report(
        &self,
        manifest: &mut WorkflowManifestV1,
        unit_state: Option<UnitState>,
    ) -> TerminalReport {
        let positive_inactive = matches!(unit_state, Some(st) if st != UnitState::Active);
        if let Some(mut existing) = manifest.terminal.clone() {
            if positive_inactive {
                existing.cleanup_confirmed = true;
                manifest.terminal = Some(existing.clone());
            }
            return existing;
        }
        let parsed = self
            .store
            .result_path(&manifest.workflow_id)
            .ok()
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<RunnerResultV1>(&bytes).ok());

        let report = if let Some(res) = parsed {
            let (error_line, error_message, cleaned_tail) =
                extract_error_sentinel(&res.output_tail);
            let status = match res.status {
                BgTerminalStatus::Completed => TerminalStatus::Completed,
                BgTerminalStatus::Failed => TerminalStatus::Failed,
                BgTerminalStatus::Expired => TerminalStatus::Expired,
                BgTerminalStatus::Stopped => TerminalStatus::Stopped,
                BgTerminalStatus::Interrupted => TerminalStatus::Interrupted,
            };
            TerminalReport {
                workflow_id: manifest.workflow_id.clone(),
                run_incarnation: manifest.run_incarnation.clone(),
                session_id: manifest.session_id.clone(),
                status,
                exit_code: res.exit_code,
                error_line,
                error_message: error_message.or_else(|| res.reason.clone()),
                reason: res.reason,
                cleanup_confirmed: res.cleanup_confirmed && positive_inactive,
                output_tail: cleaned_tail,
                output_total_bytes: res.output_total_bytes,
                output_truncated: res.output_truncated,
                finished_at_ms: res.finished_at_ms,
            }
        } else {
            let (status, reason) = match unit_state {
                Some(UnitState::FailedOom) => {
                    (TerminalStatus::Failed, Some("oom_killed".to_owned()))
                }
                _ => (
                    TerminalStatus::Interrupted,
                    Some("workflow unit exited without terminal result".to_owned()),
                ),
            };
            TerminalReport {
                workflow_id: manifest.workflow_id.clone(),
                run_incarnation: manifest.run_incarnation.clone(),
                session_id: manifest.session_id.clone(),
                status,
                exit_code: None,
                error_line: None,
                error_message: reason.clone(),
                reason,
                cleanup_confirmed: positive_inactive,
                output_tail: String::new(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: unix_ms(),
            }
        };
        manifest.terminal = Some(report.clone());
        report
    }
}

struct StartArgs {
    workflow_id: String,
    run_incarnation: String,
    session_id: String,
    account_id: String,
    workspace_root: String,
    source_path: Option<String>,
    cwd: Option<String>,
    script: Option<String>,
    script_path: Option<String>,
    args_json: String,
    description: String,
    workspaces: Vec<String>,
    conversation_id: String,
    step_index: i64,
    timeout_ms: u64,
    lease_ttl_ms: u64,
}

#[derive(Deserialize)]
struct ErrorSentinelPayload {
    error_line: Option<i32>,
    error_message: Option<String>,
}

pub(crate) fn extract_error_sentinel(output: &str) -> (Option<i32>, Option<String>, String) {
    let mut error_line = None;
    let mut error_message = None;
    let mut kept_lines = Vec::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix(ERROR_SENTINEL)
            && let Ok(parsed) = serde_json::from_str::<ErrorSentinelPayload>(rest.trim())
        {
            error_line = parsed.error_line;
            error_message = parsed.error_message;
            continue;
        }
        kept_lines.push(line);
    }
    (
        error_line,
        error_message,
        sanitize_str(&kept_lines.join("\n")),
    )
}

fn refused(code: &str, message: &str) -> Response {
    Response::Refused {
        code: code.to_owned(),
        message: sanitize_str(message),
    }
}
