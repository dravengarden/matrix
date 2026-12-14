//! Route one Machine's memory request to the home Machine. Identity comes from
//! this Controller's session record, never from the request. Memory is
//! optional: every failure here answers "unavailable", which clients treat as
//! continuing without memory, and nothing is retried or queued.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

use super::AppState;
use crate::core::SessionMeta;
use crate::machine_protocol::MachineCommand;
use crate::machine_protocol::memory_relay::{Identity, Request, Response};
use crate::store::eval_facts::capture::{
    self, ExperimentExposure,
    observations::{self, SessionContext},
};
use crate::store::experiments::{
    ExperimentMcpCallFact, ExposureState, McpCallMode, McpCallStatus, McpDiscoverySource,
    McpProducerKind, McpServerKind, SessionExperimentAssignmentRecord, sha256_hex,
};

/// Slightly beyond the home Machine's own deadlines, so that one answers first.
const TURN_DEADLINE: Duration = Duration::from_secs(9);
const TOOL_DEADLINE: Duration = Duration::from_secs(32);
/// Memory has its own budget: it must never take capacity from execution.
const MAX_IN_FLIGHT: usize = 64;

struct Waiter {
    home: String,
    sender: oneshot::Sender<Response>,
}

pub struct Relay {
    next: AtomicU64,
    pending: Mutex<HashMap<String, Waiter>>,
    capacity: Arc<Semaphore>,
}

impl Default for Relay {
    fn default() -> Self {
        Self {
            next: AtomicU64::default(),
            pending: Mutex::default(),
            capacity: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
        }
    }
}

impl Relay {
    pub fn try_admit(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.capacity).try_acquire_owned().ok()
    }

    /// Complete one request, from the Machine it was sent to only.
    pub fn complete(&self, machine_id: &str, request_id: &str, response: Response) {
        let mut pending = self.pending.lock();
        if pending
            .get(request_id)
            .is_some_and(|waiter| waiter.home == machine_id)
            && let Some(waiter) = pending.remove(request_id)
        {
            let _ = waiter.sender.send(response);
        }
    }
}

fn session_machine_workspace(
    meta: &crate::core::SessionMeta,
) -> Result<(String, Option<String>), &'static str> {
    match meta.execution_binding.as_ref() {
        None => Ok((meta.machine_id.clone(), meta.workspace_id.clone())),
        Some(binding) if binding.is_colocated() => {
            let colocated = binding.colocated().ok_or("unreadable execution binding")?;
            if !colocated.accepts_launch(
                &meta.provider,
                &meta.id,
                &meta.provider_account_id,
                &meta.cwd,
            ) || colocated.pending.machine_id != meta.machine_id
            {
                return Err("unreadable execution binding");
            }
            Ok((colocated.pending.machine_id, Some(colocated.workspace.id)))
        }
        Some(binding) => {
            let binding = binding
                .decode()
                .map_err(|_| "unreadable execution binding")?;
            Ok((binding.environment.machine_id, Some(binding.workspace.id)))
        }
    }
}

/// The identity a Machine may act for: its own, memory-enabled session.
async fn identity(
    state: &AppState,
    machine_id: &str,
    meta: Option<&SessionMeta>,
    tools: bool,
) -> Result<Identity, &'static str> {
    let meta = meta.ok_or("unknown session")?;
    if meta.machine_id != machine_id {
        return Err("session runs on another Machine");
    }
    if meta.system {
        return Err("system sessions have no memory");
    }
    let switches = super::agent_tools::admitted_tools(state, meta).await.memory;
    if !(if tools {
        switches.tools
    } else {
        switches.recall
    }) {
        return Err("memory is off for this session");
    }
    let (machine, workspace) = session_machine_workspace(meta)?;
    Ok(Identity {
        provider: meta.provider.clone(),
        session: meta.id.clone(),
        machine,
        workspace,
        surface_id: None,
    })
}

pub async fn handle(
    state: &Arc<AppState>,
    machine_id: &str,
    session_id: &str,
    agent_no: Option<u32>,
    request: Request,
) -> Response {
    let gate = state.hub.agent_advance_gate(session_id);
    let _agent = gate.lock().await;
    let info = state.hub.session_info(session_id);
    let meta = info.as_ref().map(|info| &info.meta);
    let recall = request.path == "/v1/context";
    let agent_matches = state.hub.matches_runtime_agent(session_id, agent_no);
    let response = if agent_matches {
        handle_relay(state, machine_id, session_id, meta, request).await
    } else {
        Response {
            status: 403,
            body: "session agent changed".into(),
        }
    };
    if recall && let Some(meta) = meta.filter(|meta| meta.machine_id == machine_id) {
        observations::prompt_footprint_for(
            session_id,
            || {
                let mut context = SessionContext::from_meta(meta);
                if !agent_matches {
                    context.envelope.agent_no = None;
                }
                context
            },
            "memory_relay_recall",
            response.body.len(),
        );
    }
    response
}

async fn handle_relay(
    state: &Arc<AppState>,
    machine_id: &str,
    session_id: &str,
    meta: Option<&SessionMeta>,
    request: Request,
) -> Response {
    let started = std::time::Instant::now();
    let req_body = request.is_mcp_path().then(|| request.body.clone());
    match relay(state, machine_id, session_id, meta, request).await {
        Ok((response, bound_assignment, effective_path)) => {
            if let (Some(req_body), Some(meta)) = (req_body, meta) {
                record_memory_relay_telemetry(
                    state,
                    &effective_path,
                    &req_body,
                    &response,
                    bound_assignment.as_ref(),
                    started.elapsed(),
                    meta,
                )
                .await;
            }
            response
        }
        Err(reason) => {
            let response = refusal_response(reason);
            if !matches!(response.status, 403 | 410) {
                tracing::debug!(
                    machine = machine_id,
                    session = session_id,
                    reason,
                    "memory relay refused"
                );
            }
            response
        }
    }
}

/// Map relay refusal reasons to HTTP responses. Experiment admission, safety
/// fence, target-validation, surface-binding, and home-Machine protocol upgrade
/// denials must return HTTP 403 so the runtime Machine's `MemoryRelay` never
/// treats them as transient 503 outages eligible for `cached_outage_fallback`.
fn refusal_response(reason: &str) -> Response {
    match reason {
        "retired_matrix_surface" => Response {
            status: 410,
            body: format!(r#"{{"error":"{reason}"}}"#),
        },
        "capability_fenced_safety"
        | "surface_binding_mismatch"
        | "invalid_experiment_surface_target"
        | "experiment_admission_lookup_failed"
        | "memory_home_machine_upgrade_required" => Response {
            status: 403,
            body: format!(r#"{{"error":"{reason}"}}"#),
        },
        _ => Response::unavailable(),
    }
}

// The experiment layer, server kind, and event-id domain are durable
// Matrix telemetry identifiers, independent of the Zion backend name.
async fn record_memory_relay_telemetry(
    state: &Arc<AppState>,
    req_path: &str,
    req_body: &str,
    response: &Response,
    bound_assignment: Option<&SessionExperimentAssignmentRecord>,
    elapsed: Duration,
    meta: &SessionMeta,
) {
    let msg: serde_json::Value = serde_json::from_str(req_body).unwrap_or_default();
    let rpc_method = msg["method"].as_str().unwrap_or("");
    let (tool_name, mode, inner_op) = match rpc_method {
        "initialize" | "tools/list" | "resources/list" | "server/discover" => (
            "other".to_owned(),
            McpCallMode::Discovery,
            "tools.list".to_owned(),
        ),
        "tools/call" => {
            let tool = msg["params"]["name"].as_str().unwrap_or("other");
            let mode = McpCallMode::Direct;
            let op = match tool {
                "memory_search" => "memory.search",
                "memory_get" => {
                    if msg["params"]["arguments"]["ids"].is_array() {
                        "memory.get_batch"
                    } else {
                        "memory.get"
                    }
                }
                "memory_put" => "memory.put",
                "memory_forget" => "memory.forget",
                _ => "other",
            };
            (tool.to_owned(), mode, op.to_owned())
        }
        _ => return,
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    let session_id = &meta.id;
    let session_created_at_ms = bound_assignment
        .map(|assignment| assignment.session_created_at_ms)
        .or(meta.created_at_ms)
        .unwrap_or_default();
    let rpc_id = msg["id"].to_string();
    let event_id = sha256_hex(&format!(
        "matrix-relay:{session_id}:{req_path}:{rpc_method}:{rpc_id}:{now_ms}"
    ))[..32]
        .to_owned();
    let resp_json: serde_json::Value = serde_json::from_str(&response.body).unwrap_or_default();
    let is_error = response.status >= 400
        || resp_json.get("error").is_some()
        || resp_json
            .pointer("/result/isError")
            .and_then(serde_json::Value::as_bool)
            == Some(true);
    let truncated = response.body.contains("\"truncated\":true");
    let help_topic = if mode == McpCallMode::Help {
        msg["params"]["arguments"]["help"]
            .as_str()
            .map(str::to_owned)
    } else {
        None
    };
    let fact = ExperimentMcpCallFact {
        agent_no: i32::try_from(meta.active_agent_no).unwrap_or(1),
        session_id: meta.id.clone(),
        session_created_at_ms,
        producer_kind: McpProducerKind::MachineMemoryRelay,
        event_id,
        subagent_id: None,
        occurred_at_ms: now_ms,
        ingested_at_ms: now_ms,
        provider: meta.provider.clone(),
        model_bucket: "other".to_owned(),
        server: McpServerKind::Matrix,
        tool_name,
        mode,
        inner_op,
        inner_call_bucket: "1".to_owned(),
        help_topic,
        is_repeat_help: false,
        is_paginated: false,
        discovery_source: if mode == McpCallMode::Discovery {
            Some(McpDiscoverySource::Live)
        } else {
            None
        },
        status: if is_error {
            McpCallStatus::Error
        } else {
            McpCallStatus::Ok
        },
        error_code: is_error.then(|| "unavailable".to_owned()),
        truncated,
        response_bytes: i64::try_from(response.body.len()).unwrap_or(i64::MAX),
        duration_ms: i64::try_from(elapsed.as_millis()).unwrap_or(0),
        safety_flag: None,
    };
    if capture::enabled() {
        let overrides = state.hub.session_experiment_overrides(&meta.id);
        let context = SessionContext::from_meta(meta).with_mcp_config(overrides.as_ref(), None);
        if let Some(observation) = observations::mcp_call(&fact, context) {
            observation.emit();
        }
    }
    if let Some(store) = &state.store {
        crate::logs::wait_cache::record_mcp_call(&fact);
        if let Some(assignment) = bound_assignment {
            let exposure = (response.status == 200
                && assignment.exposure_state == ExposureState::AssignedPending)
                .then(|| ExperimentExposure::from(assignment));
            let _ = capture::submit_experiment(store, fact, exposure).await;
        }
    }
}

async fn relay(
    state: &Arc<AppState>,
    machine_id: &str,
    session_id: &str,
    meta: Option<&SessionMeta>,
    mut request: Request,
) -> Result<(Response, Option<SessionExperimentAssignmentRecord>, String), &'static str> {
    request.validate().map_err(|_| "invalid request")?;
    let mut identity = identity(state, machine_id, meta, request.path != "/v1/context").await?;
    let _agent_no = meta
        .and_then(|meta| i32::try_from(meta.active_agent_no).ok())
        .ok_or("invalid agent number")?;
    if request.path == "/mcp/blitz" {
        return Err("retired_matrix_surface");
    }
    let mut bound_assignment = None;
    if request.is_mcp_path()
        && let Some(store) = state.store.as_ref()
    {
        // Single-query atomic safety-fence + assignment admission (C3/H6):
        // eliminates any TOCTOU window where a safety fence commits between two
        // reads, and fails closed if admission lookup fails or the row is fenced.
        match store
            .effective_session_experiment_admission(
                session_id,
                crate::store::experiments::ExperimentLayer::MatrixMcp,
            )
            .await
            .map_err(|_| "experiment_admission_lookup_failed")?
        {
            crate::store::experiments::SessionExperimentAdmission::Unassigned => {}
            crate::store::experiments::SessionExperimentAdmission::Fenced => {
                return Err("capability_fenced_safety");
            }
            crate::store::experiments::SessionExperimentAdmission::Active(assign) => {
                apply_matrix_assignment_target(&assign, &mut identity, &mut request)?;
                bound_assignment = Some(assign);
            }
        }
    }
    let home = state
        .service_config
        .get(&crate::config::schema::MEMORY_HOME_MACHINES)
        .into_iter()
        .next()
        .ok_or("no memory home Machine is configured")?;
    let (connection, home_protocol) = state
        .machine_control
        .connection_protocol(&home)
        .ok_or("the memory home Machine is not connected")?;
    prepare_home_relay_for_protocol(home_protocol, &mut identity, &mut request)?;
    let effective_path = request.path.clone();
    let request_id = format!(
        "memory-{}",
        state.extensions.memory.next.fetch_add(1, Ordering::Relaxed)
    );
    let deadline = if request.is_mcp_path() {
        TOOL_DEADLINE
    } else {
        TURN_DEADLINE
    };
    let (sender, receiver) = oneshot::channel();
    state
        .extensions
        .memory
        .pending
        .lock()
        .insert(request_id.clone(), Waiter { home, sender });
    let sent = state.machine_control.send_on_connection(
        &connection,
        MachineCommand::MemoryRelay {
            request_id: request_id.clone(),
            identity,
            request,
        },
    );
    let response = if sent.is_ok() {
        tokio::time::timeout(deadline, receiver)
            .await
            .ok()
            .and_then(Result::ok)
    } else {
        None
    };
    state.extensions.memory.pending.lock().remove(&request_id);
    let response = response.ok_or("the memory home Machine did not answer")?;
    Ok((response, bound_assignment, effective_path))
}

/// Validate and apply a session's assigned `matrix_mcp` target to the outbound
/// relay identity and request path. Fails closed on fenced rows, incomplete or
/// non-string targets, invalid `(surface_id, mcp_path)` pairs, or cross-surface
/// path mismatches before forwarding.
fn apply_matrix_assignment_target(
    assign: &crate::store::experiments::SessionExperimentAssignmentRecord,
    identity: &mut Identity,
    request: &mut Request,
) -> Result<(), &'static str> {
    if assign.exposure_state == crate::store::experiments::ExposureState::Fenced {
        return Err("capability_fenced_safety");
    }
    let target = serde_json::from_str::<serde_json::Value>(&assign.resolved_target_json)
        .map_err(|_| "invalid_experiment_surface_target")?;
    let surface_id = target
        .get("surface_id")
        .and_then(serde_json::Value::as_str)
        .ok_or("invalid_experiment_surface_target")?;
    let expected_path = target
        .get("mcp_path")
        .and_then(serde_json::Value::as_str)
        .ok_or("invalid_experiment_surface_target")?;
    if surface_id == "blitz_lean" {
        return Err("retired_matrix_surface");
    }
    if crate::store::experiments::matrix_surface_to_path(surface_id).ok() != Some(expected_path) {
        return Err("invalid_experiment_surface_target");
    }
    if !matches!(request.path.as_str(), "/mcp" | "/mcp/direct") {
        return Err("surface_binding_mismatch");
    }
    request.path = "/mcp".to_owned();
    identity.surface_id = Some(surface_id.to_owned());
    Ok(())
}

/// Gate `memory_relay::Identity::surface_id` and `/mcp/direct` against the
/// memory home Machine's negotiated protocol version so older Machines preserve
/// split `/mcp/direct` routing on 62..=70 and pre-62 Machines never receive
/// unknown fields or unsupported surface paths.
fn prepare_home_relay_for_protocol(
    home_protocol: u16,
    identity: &mut Identity,
    request: &mut Request,
) -> Result<(), &'static str> {
    if request.path == "/mcp/blitz" {
        return Err("retired_matrix_surface");
    }
    if home_protocol >= crate::machine_protocol::UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION {
        if request.path == "/mcp/direct" {
            request.path = "/mcp".to_owned();
        }
        return Ok(());
    }
    if home_protocol >= crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION {
        return match identity.surface_id.as_deref() {
            Some("direct_v2") => Err("memory_home_machine_upgrade_required"),
            Some("direct_v1") => {
                request.path = "/mcp/direct".to_owned();
                Ok(())
            }
            Some("legacy_hybrid") => {
                request.path = "/mcp".to_owned();
                Ok(())
            }
            None => Ok(()),
            Some(_) => Err("invalid_experiment_surface_target"),
        };
    }
    if request.path == "/mcp/direct" {
        return Err("memory_home_machine_upgrade_required");
    }
    if let Some(surface_id) = identity.surface_id.as_deref() {
        // Only a verified baseline `legacy_hybrid` binding on `/mcp` can omit
        // `surface_id` safely on a pre-62 home Machine.
        if surface_id != "legacy_hybrid" || request.path != "/mcp" {
            return Err("memory_home_machine_upgrade_required");
        }
        identity.surface_id = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::{
        COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION, EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION,
        MACHINE_PROTOCOL_VERSION, MEMORY_RELAY_PROTOCOL_VERSION,
        SWARM_LAUNCH_POLICY_PROTOCOL_VERSION, UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION,
        WORKFLOWS_PROTOCOL_VERSION,
    };

    fn sample_identity(surface_id: Option<&str>) -> Identity {
        Identity {
            provider: "antigravity".to_owned(),
            session: "sess-1".to_owned(),
            machine: "hawk".to_owned(),
            workspace: Some("columbus".to_owned()),
            surface_id: surface_id.map(str::to_owned),
        }
    }

    fn sample_request(path: &str) -> Request {
        Request {
            path: path.to_owned(),
            body: r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_owned(),
            headers: Vec::new(),
        }
    }

    #[test]
    fn pre_62_home_machine_strips_baseline_surface_and_rejects_non_baseline_surfaces() {
        for legacy_protocol in [
            SWARM_LAUNCH_POLICY_PROTOCOL_VERSION,
            WORKFLOWS_PROTOCOL_VERSION,
        ] {
            // Baseline legacy_hybrid on /mcp strips surface_id cleanly and fits protocol 41.
            let mut baseline_id = sample_identity(Some("legacy_hybrid"));
            let mut baseline_req = sample_request("/mcp");
            prepare_home_relay_for_protocol(legacy_protocol, &mut baseline_id, &mut baseline_req)
                .unwrap();
            assert!(baseline_id.surface_id.is_none());
            let cmd = MachineCommand::MemoryRelay {
                request_id: "mem-1".to_owned(),
                identity: baseline_id,
                request: baseline_req,
            };
            assert_eq!(cmd.minimum_protocol(), MEMORY_RELAY_PROTOCOL_VERSION);

            // Non-baseline surfaces fail closed before touching the WebSocket.
            let mut direct_id = sample_identity(Some("direct_v1"));
            assert_eq!(
                prepare_home_relay_for_protocol(
                    legacy_protocol,
                    &mut direct_id,
                    &mut sample_request("/mcp/direct"),
                ),
                Err("memory_home_machine_upgrade_required")
            );

            let mut blitz_id = sample_identity(Some("blitz_lean"));
            assert_eq!(
                prepare_home_relay_for_protocol(
                    legacy_protocol,
                    &mut blitz_id,
                    &mut sample_request("/mcp/blitz"),
                ),
                Err("retired_matrix_surface")
            );

            // Even unassigned /mcp/direct is rejected below protocol 62.
            let mut unassigned_id = sample_identity(None);
            assert_eq!(
                prepare_home_relay_for_protocol(
                    legacy_protocol,
                    &mut unassigned_id,
                    &mut sample_request("/mcp/direct"),
                ),
                Err("memory_home_machine_upgrade_required")
            );

            let mut unassigned_blitz = sample_identity(None);
            assert_eq!(
                prepare_home_relay_for_protocol(
                    legacy_protocol,
                    &mut unassigned_blitz,
                    &mut sample_request("/mcp/blitz")
                ),
                Err("retired_matrix_surface")
            );

            // legacy_hybrid is only baseline-equivalent on /mcp, never on /mcp/blitz.
            let mut legacy_on_blitz = sample_identity(Some("legacy_hybrid"));
            assert_eq!(
                prepare_home_relay_for_protocol(
                    legacy_protocol,
                    &mut legacy_on_blitz,
                    &mut sample_request("/mcp/blitz"),
                ),
                Err("retired_matrix_surface")
            );
        }
    }

    #[test]
    fn protocol_62_to_70_home_preserves_direct_v1_split_path_and_blocks_direct_v2() {
        for proto in [
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION,
            COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION,
        ] {
            let mut direct_v1_id = sample_identity(Some("direct_v1"));
            let mut direct_v1_req = sample_request("/mcp");
            prepare_home_relay_for_protocol(proto, &mut direct_v1_id, &mut direct_v1_req).unwrap();
            assert_eq!(direct_v1_id.surface_id.as_deref(), Some("direct_v1"));
            assert_eq!(direct_v1_req.path, "/mcp/direct");
            let cmd = MachineCommand::MemoryRelay {
                request_id: "mem-2".to_owned(),
                identity: direct_v1_id,
                request: direct_v1_req,
            };
            assert_eq!(
                cmd.minimum_protocol(),
                EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
            );

            let mut direct_v2_id = sample_identity(Some("direct_v2"));
            let mut direct_v2_req = sample_request("/mcp");
            assert_eq!(
                prepare_home_relay_for_protocol(proto, &mut direct_v2_id, &mut direct_v2_req),
                Err("memory_home_machine_upgrade_required")
            );
        }
    }

    #[test]
    fn protocol_71_home_unifies_direct_v1_and_direct_v2_on_mcp() {
        for (surface, req_path, expected_min_proto) in [
            (
                "direct_v1",
                "/mcp/direct",
                EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION,
            ),
            ("direct_v2", "/mcp", UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION),
        ] {
            let mut id = sample_identity(Some(surface));
            let mut req = sample_request(req_path);
            prepare_home_relay_for_protocol(MACHINE_PROTOCOL_VERSION, &mut id, &mut req).unwrap();
            assert_eq!(req.path, "/mcp");
            let cmd = MachineCommand::MemoryRelay {
                request_id: "mem-71".to_owned(),
                identity: id,
                request: req,
            };
            assert_eq!(cmd.minimum_protocol(), expected_min_proto);
        }
    }

    #[test]
    fn matrix_assignment_target_refuses_fenced_or_incomplete_targets_before_relay() {
        use crate::store::experiments::{
            AssignmentSource, ExperimentLayer, ExposureState, SessionExperimentAssignmentRecord,
        };

        let make_assign =
            |exposure_state: ExposureState, target_json: &str| SessionExperimentAssignmentRecord {
                agent_no: 1,
                session_id: "sess-1".to_owned(),
                session_created_at_ms: 1,
                experiment_id: "exp-matrix".to_owned(),
                experiment_revision: 1,
                layer: ExperimentLayer::MatrixMcp,
                arm_id: Some("treatment".to_owned()),
                assignment_prob_bps: Some(5000),
                assignment_source: AssignmentSource::Randomized,
                exposure_state,
                ineligible_reason: None,
                resolved_target_json: target_json.to_owned(),
                assigned_at_ms: 1,
            };

        // Fenced assignment must never forward.
        let fenced = make_assign(
            ExposureState::Fenced,
            r#"{"surface_id":"direct_v1","mcp_path":"/mcp/direct"}"#,
        );
        let mut id = sample_identity(None);
        let mut req = sample_request("/mcp");
        assert_eq!(
            apply_matrix_assignment_target(&fenced, &mut id, &mut req),
            Err("capability_fenced_safety")
        );

        // Incomplete or mismatched JSON targets must fail closed without falling
        // through to a pre-62 home Machine as verified unassigned `/mcp/blitz`.
        for bad_target in [
            r#"{}"#,
            r#"{"surface_id":"direct_v1"}"#,
            r#"{"mcp_path":"/mcp/blitz"}"#,
            r#"{"surface_id":123,"mcp_path":"/mcp/blitz"}"#,
            r#"{"surface_id":"legacy_hybrid","mcp_path":"/mcp/blitz"}"#,
            r#"{"surface_id":"unknown_surface","mcp_path":"/mcp/blitz"}"#,
        ] {
            let bad = make_assign(ExposureState::AssignedPending, bad_target);
            let mut id = sample_identity(None);
            let mut req = sample_request("/mcp/blitz");
            assert_eq!(
                apply_matrix_assignment_target(&bad, &mut id, &mut req),
                Err("invalid_experiment_surface_target"),
                "expected refusal for target {bad_target}"
            );
            assert!(id.surface_id.is_none());
        }

        // Valid target rewrites generic `/mcp` and rejects explicit cross-surface paths.
        let direct = make_assign(
            ExposureState::AssignedPending,
            r#"{"surface_id":"direct_v1","mcp_path":"/mcp/direct"}"#,
        );
        let mut id = sample_identity(None);
        let mut req = sample_request("/mcp");
        apply_matrix_assignment_target(&direct, &mut id, &mut req).unwrap();
        assert_eq!(id.surface_id.as_deref(), Some("direct_v1"));
        assert_eq!(req.path, "/mcp");

        let mut wrong_id = sample_identity(None);
        let mut wrong_req = sample_request("/mcp/blitz");
        assert_eq!(
            apply_matrix_assignment_target(&direct, &mut wrong_id, &mut wrong_req),
            Err("surface_binding_mismatch")
        );

        let blitz_assign = make_assign(
            ExposureState::AssignedPending,
            r#"{"surface_id":"blitz_lean","mcp_path":"/mcp/blitz"}"#,
        );
        let mut blitz_id = sample_identity(None);
        let mut blitz_req = sample_request("/mcp");
        assert_eq!(
            apply_matrix_assignment_target(&blitz_assign, &mut blitz_id, &mut blitz_req),
            Err("retired_matrix_surface")
        );
    }

    #[test]
    fn admission_refusals_return_non_cacheable_403_or_410_and_outages_return_503() {
        let retired = refusal_response("retired_matrix_surface");
        assert_eq!(retired.status, 410);
        assert_eq!(retired.body, r#"{"error":"retired_matrix_surface"}"#);

        for reason in [
            "capability_fenced_safety",
            "surface_binding_mismatch",
            "invalid_experiment_surface_target",
            "experiment_admission_lookup_failed",
            "memory_home_machine_upgrade_required",
        ] {
            let resp = refusal_response(reason);
            assert_eq!(resp.status, 403, "expected HTTP 403 for {reason}");
            assert_eq!(resp.body, format!(r#"{{"error":"{reason}"}}"#));
        }

        for outage in [
            "the memory home Machine is not connected",
            "the memory home Machine did not answer",
            "no memory home Machine is configured",
            "memory is off for this session",
        ] {
            let resp = refusal_response(outage);
            assert_eq!(resp.status, 503, "expected HTTP 503 for {outage}");
        }
    }

    #[test]
    fn colocated_binding_resolves_memory_identity_and_rejects_pending_or_mismatched() {
        let account: crate::provider_account::ProviderAccountId =
            "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap();
        let pending = crate::execution_environment::ColocatedPendingV1 {
            schema: 1,
            phase: crate::execution_environment::COLOCATED_PENDING_PHASE.into(),
            preparation_id: "prep-1".into(),
            session_id: "sess-ag".into(),
            machine_id: "hawk".into(),
            workspace_id: "columbus".into(),
            source_path: "/srv/storage/fast0/workspaces/columbus".into(),
            account_id: account.clone(),
            base_session_id: None,
            include_uncommitted: None,
        };
        let finalized = pending
            .finalize(
                crate::execution_environment::WorkspaceLocation {
                    id: "columbus".into(),
                    worktree_id: "sess-ag".into(),
                    source_path: "/srv/storage/fast0/workspaces/columbus".into(),
                    cwd: "/srv/storage/fast0/agent/sessions/sess-ag".into(),
                },
                "incarnation-1".into(),
            )
            .unwrap();

        let hub = crate::core::Hub::new();
        hub.create_session(crate::core::SessionRegistration {
            id: "sess-ag".into(),
            provider: "antigravity".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: account,
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: Some("columbus".into()),
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(&finalized).unwrap(),
            )),
            cwd: "/srv/storage/fast0/agent/sessions/sess-ag".into(),
            title: "sess-ag".into(),
            origin: crate::core::SessionOrigin::default(),
            owner_user_id: None,
            owner_username: None,
            system: false,
        });
        let mut meta = hub.session_info("sess-ag").unwrap().meta;
        assert_eq!(
            session_machine_workspace(&meta),
            Ok(("hawk".into(), Some("columbus".into())))
        );

        // Pending colocated binding must fail closed before finalization.
        meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(&pending).unwrap(),
        ));
        assert_eq!(
            session_machine_workspace(&meta),
            Err("unreadable execution binding")
        );

        // Mismatched machine on finalized colocated binding must fail closed.
        meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(&finalized).unwrap(),
        ));
        meta.machine_id = "falcon".into();
        assert_eq!(
            session_machine_workspace(&meta),
            Err("unreadable execution binding")
        );
    }
}
