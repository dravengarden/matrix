//! `MachineCommand` family routed by `handle_machine_command`: Session execution, code buffers, project listing, worker exits, adapter and Plugin host requests, and reconciliation.

use super::*;

mod account_remove;
mod native_purge;

pub(super) fn handle(
    command: MachineCommand,
    context: MachineCommandContext,
    execution: &PluginExecutionScope,
) {
    let MachineCommandContext {
        protocol,
        execution_manager,
        background_commands,
        workflows,
        service_id,
        machine_id,
        events,
        components,
        providers,
        zed_adapter_socket,
        code_adapter_socket,
        worktree_roots,
        workspaces,
        login_sessions,
        durable_state,
        ..
    } = context;
    match command {
        MachineCommand::Execution {
            request_id,
            request,
        } => spawn_execution_command(execution_manager, workspaces, events, request_id, *request),
        MachineCommand::CodeBufferNavigation {
            request_id,
            request,
        } => {
            let invocation = execution.code_navigation(*request);
            tokio::spawn(async move {
                let result = async {
                    Ok::<_, anyhow::Error>(serde_json::to_value(
                        providers.navigate_code_buffer(invocation?).await?,
                    )?)
                }
                .await;
                let _ = events.send(MachineEvent::AdapterResponse {
                    request_id,
                    accepted: result.is_ok(),
                    payload: result.ok(),
                    detail: None,
                    refusal: None,
                });
            });
        }
        MachineCommand::CodeBufferSync {
            request_id,
            request,
        } => {
            // Capture the actual connection before spawning or waiting. Wire
            // data and a read lease alone cannot construct an invocation.
            let invocation = execution.code_buffer_sync(*request);
            tokio::spawn(async move {
                let result = async {
                    Ok::<_, anyhow::Error>(serde_json::to_value(
                        providers.synchronize_code_buffer(invocation?).await?,
                    )?)
                }
                .await;
                let _ = events.send(MachineEvent::AdapterResponse {
                    request_id,
                    accepted: result.is_ok(),
                    payload: result.ok(),
                    detail: None,
                    refusal: None,
                });
            });
        }
        MachineCommand::Projects {
            request_id,
            service_id: requested_service,
            machine_id: requested_machine,
            request,
        } => {
            if service_id.as_deref() != Some(requested_service.as_str())
                || machine_id != requested_machine
            {
                let _ = events.send(MachineEvent::AdapterResponse {
                    request_id,
                    accepted: false,
                    payload: None,
                    detail: Some("Project request site mismatch".into()),
                    refusal: None,
                });
                return;
            }
            tokio::spawn(async move {
                let mutation = matches!(
                    request,
                    crate::machine_protocol::projects::Request::Upsert { .. }
                        | crate::machine_protocol::projects::Request::Remove { .. }
                        | crate::machine_protocol::projects::Request::Adopt { .. }
                );
                let registry = Arc::clone(&workspaces);
                let result = tokio::task::spawn_blocking(move || registry.project_request(request))
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(std::convert::identity);
                if mutation && result.is_ok() {
                    let components =
                        collect_inventory(&components, zed_adapter_socket.as_deref()).await;
                    let (snapshot, identities) = workspaces.advertisement();
                    let _ = events.send(MachineEvent::Inventory {
                        components,
                        workspace_identities: Some(identities),
                        workspaces: Some(snapshot.workspaces),
                        workspace_revision: snapshot.revision,
                        workspace_owner: Some(snapshot.owner),
                        observed_at_ms: unix_ms(),
                    });
                }
                let _ = events.send(MachineEvent::AdapterResponse {
                    request_id,
                    accepted: result.is_ok(),
                    payload: result.as_ref().ok().cloned(),
                    detail: result.err().map(|error| format!("{error:#}")),
                    refusal: None,
                });
            });
        }
        MachineCommand::QueryWorkerExit { request_id, worker } => {
            query_worker_exit(protocol, &providers, &events, request_id, &worker);
        }
        MachineCommand::AccountSandboxFence { request_id, fence } => {
            spawn_fence(
                providers,
                durable_state,
                login_sessions,
                events,
                request_id,
                fence,
            );
        }
        MachineCommand::AccountSandboxRemove { request_id, remove } => {
            account_remove::spawn(
                providers,
                durable_state,
                login_sessions,
                events,
                request_id,
                remove,
            );
        }
        MachineCommand::PurgeNativeConversation { request_id, purge } => {
            native_purge::spawn(providers, durable_state, events, request_id, purge);
        }
        MachineCommand::BackgroundCommand {
            request_id,
            request,
        } => spawn_background_command(
            background_commands,
            execution_manager,
            workspaces,
            worktree_roots,
            events,
            request_id,
            *request,
        ),
        MachineCommand::Workflow {
            request_id,
            request,
        } => spawn_workflow_command(
            workflows,
            execution_manager,
            workspaces,
            worktree_roots,
            events,
            request_id,
            *request,
        ),
        MachineCommand::AdapterRequest {
            request_id,
            adapter,
            payload,
            workspace_incarnation,
        } => {
            #[cfg(target_os = "linux")]
            let observer_grant = (adapter == crate::machine_protocol::code_observer::ADAPTER)
                .then(|| observation::capture(&payload, execution_manager.calls()))
                .flatten();
            #[cfg(not(target_os = "linux"))]
            let observer_grant = None;
            let ctx = AdapterRequestContext {
                observer_grant,
                providers,
                zed_adapter_socket,
                code_adapter_socket,
                worktree_roots,
                workspaces: workspaces.snapshot().workspaces,
                root_identities: workspaces.identities(),
                session_identities: Arc::clone(&workspaces.session_identities),
                session_workspaces: Arc::clone(&workspaces),
                workspace_incarnation,
                events,
                durable_state,
            };
            tokio::spawn(run_adapter_request(request_id, adapter, payload, ctx));
        }
        MachineCommand::InvokePluginHost {
            request_id,
            plugin_id,
            plugin_version,
            generation_digest,
            auth_generation,
            operation,
            payload,
        } => {
            spawn_plugin_host(
                (protocol, providers),
                events,
                execution,
                request_id,
                crate::machine_plugins::PluginHostRequest {
                    plugin_id,
                    plugin_version,
                    generation_digest,
                    auth_generation,
                    operation,
                    payload,
                },
            );
        }
        MachineCommand::Reconcile {
            request_id,
            components: desired,
        } => {
            tokio::spawn(reconcile(request_id, desired, components, events));
        }
        other => tracing::error!(
            command = ?std::mem::discriminant(&other),
            "machine command routed to the wrong family (command_sessions)"
        ),
    }
}

async fn reconcile(
    request_id: String,
    desired: Vec<crate::machine_protocol::DesiredComponent>,
    components: Arc<ComponentStore>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
) {
    let active = components.active().unwrap_or_default();
    let restart_host = desired.iter().any(|component| {
        component_requires_host_restart(&component.id.kind)
            && !active.iter().any(|(current, _)| {
                current.id == component.id && current.digest.eq_ignore_ascii_case(&component.digest)
            })
    });
    let result = reconcile_components(request_id, desired, components).await;
    let restart_host = accepted_component_restart(restart_host, &result);
    for event in result {
        let _ = events.send(event);
    }
    if restart_host {
        // The service manager owns host replacement. Payload processes and
        // state survive; exit only after the result has had a chance to
        // reach the controller.
        tokio::time::sleep(Duration::from_millis(500)).await;
        std::process::exit(75);
    }
}

/// Persist a monotonic account fence serialized with `Admit` and `Remove`
/// under the per-account fence gate. On `Stop`, cancel and confirm exit of
/// active logins, usage collectors, orphaned native auth processes, and every
/// worker session before reporting confirmation.
fn spawn_fence(
    providers: Arc<MachinePluginStore>,
    durable_state: crate::machine_broker::DurableStateView,
    login_sessions: LoginSessions,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    fence: crate::provider_account::AccountFenceRequest,
) {
    tokio::spawn(async move {
        let stop_after_fence = matches!(
            fence.action,
            crate::provider_account::AccountFenceAction::Stop
        );
        let provider_id = fence.provider_id.clone();
        let account_id = fence.account_id.clone();
        // Hold the per-account fence gate across persistence, teardown, and
        // confirmation so a newer `Admit` cannot interleave with an older `Stop`.
        let _account_gate = providers.lock_account_fence_gate(&account_id).await;
        let providers_for_write = Arc::clone(&providers);
        let persisted =
            tokio::task::spawn_blocking(move || providers_for_write.account_sandbox_fence(&fence))
                .await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity);
        let result = match persisted {
            Ok(mut observation) if stop_after_fence => {
                let mut failures = Vec::new();
                if let Err(error) =
                    cancel_and_wait_account_logins(&login_sessions, &provider_id, &account_id).await
                {
                    failures.push(format!("native login stop: {error:#}"));
                }
                if let Err(error) = providers.cancel_and_drain_native_usage(&account_id).await {
                    failures.push(format!("native usage stop: {error:#}"));
                }
                // A running document translation is killed and drained before
                // the fence is confirmed; one that does not exit fails it. The
                // drained slot is held until the fence teardown completes, so
                // no translation starts meanwhile.
                let _translation_slot =
                    match providers.cancel_and_drain_translation(&account_id).await {
                        Ok(slot) => Some(slot),
                        Err(error) => {
                            failures.push(format!("document translation stop: {error:#}"));
                            None
                        }
                    };
                match durable_state
                    .stop_account_sessions(&provider_id, &account_id)
                    .await
                {
                    Ok(stopped) => observation.stopped = stopped,
                    Err(error) => failures.push(format!("{error:#}")),
                }
                if let Err(error) = providers
                    .for_account_readonly(&account_id)
                    .recover_fenced_native_auth_processes(&provider_id)
                    .await
                {
                    failures.push(format!("native auth recovery: {error:#}"));
                }
                if failures.is_empty() {
                    Ok(observation)
                } else {
                    Err(anyhow::anyhow!("{}", failures.join("; ")))
                }
            }
            other => other,
        };
        let (observation, detail) = match result {
            Ok(observation) => (Some(observation), None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        let _ = events.send(MachineEvent::AccountSandboxFenceObserved {
            request_id,
            observation,
            detail,
        });
    });
}

fn query_worker_exit(
    protocol: u16,
    providers: &MachinePluginStore,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    worker: &crate::provider_account::WorkerExitRequest,
) {
    let observation = (protocol >= crate::machine_protocol::PROVIDER_ACCOUNT_PROTOCOL_VERSION)
        .then(|| providers.observe_account_worker_exit(worker).ok().flatten())
        .flatten();
    let _ = events.send(MachineEvent::WorkerExitObserved {
        request_id,
        observation,
    });
}

/// Operations the generic `InvokePluginHost` route never starts: each runs
/// only under its own command's admission.
pub(super) fn generic_host_refusal(
    operation: crate::machine_protocol::PluginHostOperation,
) -> Option<&'static str> {
    match operation {
        crate::machine_protocol::PluginHostOperation::RenewCredential => {
            Some("portable_renewal_unsupported")
        }
        crate::machine_protocol::PluginHostOperation::TranslateBlocks => {
            Some("portable_translation_unsupported")
        }
        _ => None,
    }
}

fn spawn_plugin_host(
    (protocol, providers): (u16, Arc<MachinePluginStore>),
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    execution: &PluginExecutionScope,
    request_id: String,
    request: crate::machine_plugins::PluginHostRequest,
) {
    // Renewal and translation have their own admission
    // (`RenewPortableCredential`, `TranslatePortableBlocks`).
    if let Some(code) = generic_host_refusal(request.operation) {
        let _ = events.send(MachineEvent::PluginHostResponse {
            busy: None,
            request_id,
            accepted: false,
            started: false,
            payload: None,
            detail: Some(code.to_owned()),
        });
        return;
    }
    let lease = if matches!(
        request.operation,
        crate::machine_protocol::PluginHostOperation::CollectUsage
            | crate::machine_protocol::PluginHostOperation::ResetUsage
    ) {
        let Some(lease) = super::command_provider_auth::reserve_usage(
            &providers,
            protocol,
            &request.plugin_id,
            providers.account_id(),
            &request_id,
            &events,
        ) else {
            return;
        };
        lease
    } else {
        None
    };
    let invocation = execution.host(request);
    tokio::spawn(async move {
        let result = crate::account_admission::finite(
            lease,
            &providers,
            providers.invoke_host_for_protocol(invocation, protocol),
        )
        .await;
        let event = match result {
            Ok(payload) => MachineEvent::PluginHostResponse {
                busy: None,
                request_id,
                accepted: true,
                started: true,
                payload: Some(payload),
                detail: None,
            },
            Err(failure) => MachineEvent::PluginHostResponse {
                busy: if protocol
                    >= crate::machine_protocol::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION
                {
                    crate::account_admission::busy(&failure.error)
                } else {
                    None
                },
                request_id,
                accepted: false,
                started: failure.started,
                payload: None,
                detail: Some(format!("{:#}", failure.error)),
            },
        };
        let _ = events.send(event);
    });
}

pub(super) struct ExecutionStartup {
    pub service_id: Option<String>,
    pub machine_id: String,
    pub state_dir: PathBuf,
    pub systemd_user: bool,
    pub execution_config_path: Option<PathBuf>,
    pub worktree_roots: crate::session_workspace::WorktreeRoots,
    pub execution_env: Vec<String>,
    pub project_environments: execution::environment::Activation,
    pub device_config: crate::config::Handle,
    pub durable_state: crate::machine_broker::DurableStateView,
    pub sockets: [Option<PathBuf>; 4],
}

pub(super) fn start_execution_and_background(
    startup: ExecutionStartup,
) -> anyhow::Result<(
    Arc<execution::Manager>,
    Arc<crate::background_commands::Manager>,
    Arc<crate::workflows::Manager>,
)> {
    let execution_config = startup
        .execution_config_path
        .as_deref()
        .map(|path| -> anyhow::Result<execution::Configuration> {
            let bytes = std::fs::read(path)?;
            anyhow::ensure!(
                bytes.len() <= 16 * 1024,
                "execution configuration exceeds limit"
            );
            serde_json::from_slice(&bytes).context("invalid execution component configuration")
        })
        .transpose()?;
    let mut execution = execution::Manager::new(
        startup.service_id.clone(),
        startup.machine_id.clone(),
        &startup.state_dir,
        execution_config,
        startup.systemd_user,
    )?
    .with_placement(
        startup.worktree_roots,
        startup.execution_env.clone(),
        startup.project_environments,
    )
    .with_broker_state(startup.durable_state);
    if startup.service_id.is_some() {
        match crate::managed_calls::host::CallHost::new(&startup.state_dir) {
            Ok(calls) => execution = execution.with_calls(calls),
            Err(error) => tracing::warn!(%error, "managed call ingress unavailable"),
        }
    }
    let execution = execution.start_with_device_config(startup.device_config);
    let background_commands = crate::background_commands::Manager::from_machine_cli(
        startup.state_dir.clone(),
        startup.service_id.clone(),
        startup.machine_id.clone(),
        startup.sockets.clone(),
        startup.execution_env.clone(),
    )?;
    let workflows = crate::workflows::Manager::from_machine_cli(
        startup.state_dir,
        startup.service_id,
        startup.machine_id,
        startup.sockets,
        startup.execution_env,
    )?;
    Ok((execution, background_commands, workflows))
}

pub(super) async fn reconcile_welcome_components(
    components: &Arc<ComponentStore>,
    desired_components: Vec<crate::machine_protocol::DesiredComponent>,
) -> (Vec<MachineEvent>, bool) {
    let active = components.active().unwrap_or_default();
    let restart_host = desired_components.iter().any(|component| {
        component_requires_host_restart(&component.id.kind)
            && !active.iter().any(|(current, _)| {
                current.id == component.id && current.digest.eq_ignore_ascii_case(&component.digest)
            })
    });
    let events = reconcile_components(
        "welcome".to_owned(),
        desired_components,
        Arc::clone(components),
    )
    .await;
    let restart_host = accepted_component_restart(restart_host, &events);
    (events, restart_host)
}

pub(super) fn compute_challenge_proof(
    proof_version: u16,
    challenge_id: &str,
    nonce: &str,
    expires_at_ms: i64,
    hello: &MachineHello,
) -> Vec<u8> {
    if proof_version >= 3 {
        crate::machine_protocol::challenge_proof_v3(challenge_id, nonce, expires_at_ms, hello)
    } else if proof_version >= 2 {
        crate::machine_protocol::challenge_proof_v2(challenge_id, nonce, expires_at_ms, hello)
    } else {
        crate::machine_protocol::challenge_proof_v1(challenge_id, nonce, expires_at_ms, hello)
    }
}

fn spawn_execution_command(
    execution_manager: Arc<execution::Manager>,
    workspaces: Arc<WorkspaceConfig>,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    request: crate::machine_protocol::execution::Request,
) {
    let workspaces = workspaces.snapshot().workspaces;
    tokio::spawn(async move {
        let response = execution_manager.request(request, &workspaces).await;
        let _ = events.send(MachineEvent::ExecutionResponse {
            request_id,
            response: Box::new(response),
        });
    });
}

fn spawn_background_command(
    background_commands: Arc<crate::background_commands::Manager>,
    execution_manager: Arc<execution::Manager>,
    workspaces: Arc<WorkspaceConfig>,
    worktree_roots: crate::session_workspace::WorktreeRoots,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    command: crate::machine_protocol::background_command::Command,
) {
    let target_ctx = match &command {
        crate::machine_protocol::background_command::Command::Start {
            session_id,
            workspace_root,
            source_path,
            ..
        } => {
            let (bound, storage_env) = execution_manager.background_session_context(
                session_id,
                Path::new(workspace_root),
                source_path.as_deref().map(Path::new),
            );
            let registered = workspaces
                .snapshot()
                .workspaces
                .into_iter()
                .map(|w| PathBuf::from(w.canonical_path))
                .collect();
            let wt_roots = worktree_roots.all().map(Path::to_path_buf).collect();
            Some(crate::background_commands::TargetContext {
                bound_workspace: bound,
                registered_workspaces: registered,
                worktree_roots: wt_roots,
                storage_environment: storage_env,
            })
        }
        _ => None,
    };
    tokio::spawn(async move {
        let response = background_commands
            .handle_command(command, target_ctx, events.clone())
            .await;
        let _ = events.send(MachineEvent::BackgroundCommandResponse {
            request_id,
            response: Box::new(response),
        });
    });
}

fn spawn_workflow_command(
    workflows: Arc<crate::workflows::Manager>,
    execution_manager: Arc<execution::Manager>,
    workspaces: Arc<WorkspaceConfig>,
    worktree_roots: crate::session_workspace::WorktreeRoots,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    command: crate::machine_protocol::workflow::Command,
) {
    let target_ctx = match &command {
        crate::machine_protocol::workflow::Command::Start {
            session_id,
            workspace_root,
            source_path,
            ..
        } => {
            let (bound, storage_env) = execution_manager.background_session_context(
                session_id,
                Path::new(workspace_root),
                source_path.as_deref().map(Path::new),
            );
            let registered = workspaces
                .snapshot()
                .workspaces
                .into_iter()
                .map(|w| PathBuf::from(w.canonical_path))
                .collect();
            let wt_roots = worktree_roots.all().map(Path::to_path_buf).collect();
            Some(crate::background_commands::TargetContext {
                bound_workspace: bound,
                registered_workspaces: registered,
                worktree_roots: wt_roots,
                storage_environment: storage_env,
            })
        }
        _ => None,
    };
    tokio::spawn(async move {
        let response = workflows.handle_command(command, target_ctx).await;
        let _ = events.send(MachineEvent::WorkflowResponse {
            request_id,
            response: Box::new(response),
        });
    });
}

pub(super) fn spawn_workflow_worker_policy_watcher(
    protocol: u16,
    workflows: &Arc<crate::workflows::Manager>,
    providers: &Arc<crate::machine_plugins::MachinePluginStore>,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
) -> Option<tokio::task::JoinHandle<()>> {
    (protocol >= crate::machine_protocol::WORKFLOWS_PROTOCOL_VERSION).then(|| {
        let wf_mgr = Arc::clone(workflows);
        let providers = Arc::clone(providers);
        let conn_events = events.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(10));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if conn_events.is_closed() {
                    return;
                }
                let supported = match providers.worker_command() {
                    Some(worker) => {
                        crate::machine_broker::mcp_launch::ensure_worker_accepts_workflow_agent_policy(
                            &worker,
                        )
                        .await
                        .is_ok()
                    }
                    None => false,
                };
                wf_mgr.set_worker_policy_supported(supported);
            }
        })
    })
}

#[cfg(test)]
mod generic_host_tests {
    use crate::machine_protocol::PluginHostOperation;

    #[test]
    fn renewal_and_translation_are_refused_on_the_generic_host_route() {
        assert_eq!(
            super::generic_host_refusal(PluginHostOperation::TranslateBlocks),
            Some("portable_translation_unsupported")
        );
        assert_eq!(
            super::generic_host_refusal(PluginHostOperation::RenewCredential),
            Some("portable_renewal_unsupported")
        );
        assert_eq!(
            super::generic_host_refusal(PluginHostOperation::CollectUsage),
            None
        );
    }
}
