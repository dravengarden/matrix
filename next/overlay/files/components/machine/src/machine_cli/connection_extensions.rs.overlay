//! Connection-local extension dispatch. Slow source reads never block the link.
use super::*;
use crate::mcp_binding::TransportRequest;

/// Read the same host-owned configuration used for execution keeper startup.
/// The local bridge never resolves an executable through an ambient PATH.
pub(super) fn execution_paths(
    args: &Args,
    worker_command: &Path,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let config_path = args.execution_config.clone().or_else(|| {
        args.service_id.as_ref().and_then(|_| {
            crate::config::compat::env_os(
                "MATRIX_DEFAULT_EXECUTION_CONFIG",
                "COWBOY_DEFAULT_EXECUTION_CONFIG",
            )
            .map(PathBuf::from)
        })
    });
    let cli = resolve_local_cli(config_path.as_deref(), worker_command);
    (config_path, cli)
}

fn resolve_local_cli(config_path: Option<&Path>, worker_command: &Path) -> Option<PathBuf> {
    use sha2::Digest as _;

    let configured = if let Some(path) = config_path {
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() > 16 * 1024 {
            return None;
        }
        let config: execution::Configuration = serde_json::from_slice(&bytes).ok()?;
        config.agent_cli
    } else {
        None
    };
    let path = if let Some(cli) = configured {
        crate::execution_protocol::agent_cli_directory(&cli).ok()?;
        let path = PathBuf::from(&cli.command);
        local_cli_command(&path)?;
        // Unlike split launches there is no keeper to verify this pin.
        let mut file = std::fs::File::open(&path).ok()?;
        let mut hash = sha2::Sha256::new();
        std::io::copy(&mut file, &mut hash).ok()?;
        if format!("{:x}", hash.finalize()) != cli.sha256 {
            return None;
        }
        path
    } else {
        if !worker_command.is_absolute() {
            return None;
        }
        worker_command
            .with_file_name("cowboy")
            .canonicalize()
            .ok()?
    };
    local_cli_command(&path)?;
    Some(path)
}

fn local_cli_command(path: &Path) -> Option<&str> {
    use std::os::unix::fs::PermissionsExt as _;

    let command = path.to_str()?;
    if !path.is_absolute()
        || !command.ends_with("/cowboy")
        || command.len() > 4096
        || command.contains(':')
        || command.chars().any(char::is_control)
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return None;
    }
    let metadata = path.metadata().ok()?;
    (metadata.is_file() && metadata.permissions().mode() & 0o111 != 0).then_some(command)
}

#[cfg(target_os = "linux")]
async fn native_prepare_reply(
    colocated: bool,
    cli: Option<&Path>,
    prepare: impl std::future::Future<Output = Result<serde_json::Value>>,
) -> Result<serde_json::Value> {
    let command = if colocated {
        Some(
            cli.and_then(local_cli_command)
                .context("colocated MCP requires a verified local Matrix CLI")?,
        )
    } else {
        None
    };
    let mut reply = prepare.await?;
    if let Some(command) = command {
        reply
            .as_object_mut()
            .context("invalid MCP native preparation reply")?
            .insert("command".into(), serde_json::json!(command));
    }
    Ok(reply)
}

pub(super) struct McpLink {
    #[cfg(target_os = "linux")]
    local_cli: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    sessions: Arc<crate::machine_plugins::McpSessions>,
    #[cfg(target_os = "linux")]
    scope: std::sync::Weak<PluginExecutionScope>,
    #[cfg(target_os = "linux")]
    capacity: Arc<tokio::sync::Semaphore>,
    #[cfg(target_os = "linux")]
    config: Option<crate::config::Handle>,
}

impl McpLink {
    pub(super) fn new(scope: &Arc<PluginExecutionScope>) -> Self {
        let _ = scope;
        Self {
            #[cfg(target_os = "linux")]
            local_cli: None,
            #[cfg(target_os = "linux")]
            sessions: Arc::new(crate::machine_plugins::McpSessions::new(scope)),
            #[cfg(target_os = "linux")]
            scope: Arc::downgrade(scope),
            #[cfg(target_os = "linux")]
            capacity: Arc::new(tokio::sync::Semaphore::new(8)),
            #[cfg(target_os = "linux")]
            config: None,
        }
    }

    pub(super) fn attach(config: &ControllerConfig) -> (Arc<PluginExecutionScope>, Self) {
        let scope = Arc::new(PluginExecutionScope::new(
            config.service_id.as_deref(),
            &config.machine_id,
        ));
        let link = Self::new(&scope);
        #[cfg(target_os = "linux")]
        let link = Self {
            local_cli: config.mcp_cli.clone(),
            config: Some(config.device_config.clone()),
            ..link
        };
        #[cfg(not(target_os = "linux"))]
        let _ = &config.mcp_cli;
        (scope, link)
    }

    /// Read at each open, so an edit applies to the next process.
    #[cfg(target_os = "linux")]
    fn idle_stop(&self) -> Option<std::time::Duration> {
        let seconds = self.config.as_ref().map_or(0, |config| {
            config.get(&crate::config::schema::DEVICE_EXECUTION_MCP_IDLE_STOP)
        });
        u64::try_from(seconds)
            .ok()
            .filter(|seconds| *seconds > 0)
            .map(std::time::Duration::from_secs)
    }

    #[cfg(target_os = "linux")]
    fn dispatch(
        &self,
        request_id: String,
        request: TransportRequest,
        store: Arc<MachinePluginStore>,
        events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    ) {
        if !crate::managed_calls::valid_id(&request_id) {
            return;
        }
        let reply = move |response| {
            let _ = events.send(MachineEvent::McpTransportResponse {
                request_id,
                response,
            });
        };
        if request.validate().is_err() {
            reply(serde_json::json!({"error":"invalid_mcp_request"}));
            return;
        }
        if let TransportRequest::ConfirmNative { handle } = &request {
            let sessions = Arc::clone(&self.sessions);
            let handle = handle.clone();
            tokio::spawn(async move {
                let confirmed = sessions.confirm_native_async(&handle).await;
                reply(serde_json::json!({"confirmed": confirmed}));
            });
            return;
        }
        if let TransportRequest::ReleaseNative { handle } = &request {
            let sessions = Arc::clone(&self.sessions);
            let handle = handle.clone();
            tokio::spawn(async move {
                let released = sessions.release_native_async(&handle).await;
                reply(serde_json::json!({"released": released}));
            });
            return;
        }
        if let TransportRequest::Close { handle } = &request {
            self.sessions.close(handle);
            reply(serde_json::json!({"closed":true}));
            return;
        }
        if let TransportRequest::Renew { handle, profile } = &request {
            let response = match self.sessions.renew(handle, profile) {
                Ok(()) => serde_json::json!({"renewed":true}),
                Err(_) => serde_json::json!({"error":"mcp_unavailable"}),
            };
            reply(response);
            return;
        }
        let Ok(permit) = Arc::clone(&self.capacity).try_acquire_owned() else {
            reply(serde_json::json!({"error":"mcp_capacity"}));
            return;
        };
        let sessions = Arc::clone(&self.sessions);
        let scope = self.scope.clone();
        let local_cli = self.local_cli.clone();
        let idle = self.idle_stop();
        tokio::spawn(async move {
            let _permit = permit;
            let result = match request {
                TransportRequest::PrepareNative { profile } => {
                    native_prepare_reply(
                        profile.execution_machine == profile.runtime_machine,
                        local_cli.as_deref(),
                        sessions.prepare_native(&store, *profile),
                    )
                    .await
                }
                TransportRequest::Open { profile } => sessions
                    .open(&store, *profile, idle)
                    .await
                    .map(|handle| serde_json::json!({"handle":handle})),
                TransportRequest::Request { handle, message } => sessions
                    .request(&handle, message)
                    .await
                    .map(|response| serde_json::json!({"response":response})),
                TransportRequest::Close { .. }
                | TransportRequest::Renew { .. }
                | TransportRequest::ReleaseNative { .. }
                | TransportRequest::ConfirmNative { .. } => unreachable!(),
            };
            if scope.upgrade().is_some() {
                reply(result.unwrap_or_else(|error| {
                    // The wire code stays closed; the reason belongs in this log.
                    tracing::warn!(error = %format!("{error:#}"), "MCP transport request failed");
                    // Only a request that reached no server may be sent again.
                    let code = if error.is::<crate::machine_plugins::NeverSent>() {
                        "mcp_handle_unavailable"
                    } else {
                        "mcp_unavailable"
                    };
                    serde_json::json!({"error": code})
                }));
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    fn dispatch(
        &self,
        request_id: String,
        _request: TransportRequest,
        _store: Arc<MachinePluginStore>,
        events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    ) {
        let _ = events.send(MachineEvent::McpTransportResponse {
            request_id,
            response: serde_json::json!({"error":"mcp_platform_unsupported"}),
        });
    }
}

pub(super) fn consume(
    command: MachineCommand,
    config: &ControllerConfig,
    events: &tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    mcp: &McpLink,
) -> Option<MachineCommand> {
    match command {
        MachineCommand::ManagedCallReply {
            request_id,
            response,
        } => {
            if let Some(calls) = config.execution.calls() {
                calls.reply_on(events, &request_id, response);
            }
        }
        MachineCommand::MemoryRelayReply {
            request_id,
            response,
        } => {
            if let Some(relay) = config.memory_relay.as_ref() {
                relay.reply(&request_id, response);
            }
        }
        MachineCommand::MemoryRelay {
            request_id,
            identity,
            request,
        } => {
            crate::memory_relay::serve_home(request_id, identity, request, events.clone());
        }
        MachineCommand::McpTransport {
            request_id,
            request,
        } => {
            mcp.dispatch(
                request_id,
                request,
                Arc::clone(&config.providers),
                events.clone(),
            );
        }
        command => return Some(command),
    }
    None
}

#[cfg(all(test, target_os = "linux", feature = "full"))]
mod tests;
