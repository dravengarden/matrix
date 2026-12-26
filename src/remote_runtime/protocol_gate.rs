//! Mixed-generation protocol admission and outbound command adaptation for
//! Controller -> Machine broker `CoreCommand` frames.

use std::sync::atomic::Ordering;

use super::{CoreCommand, Shared};

pub(super) const SUBSCRIPTION_UPGRADE_REASON: &str =
    "Machine runtime upgrade required for the selected subscription";
pub(super) const EXPERIMENT_UPGRADE_REASON: &str =
    "Machine runtime upgrade required for session experiment overrides";
pub(super) const DELEGATION_LAUNCH_UPGRADE_REASON: &str =
    "Machine runtime upgrade required for signed delegation launches";

/// Exhaustive extractor of every `CoreCommand` carrying a `StartSession`.
/// Adding a new launch-bearing variant forces a compile-time decision here.
pub(super) fn command_start_session(
    command: &CoreCommand,
) -> Option<&crate::runtime_wire::StartSession> {
    match command {
        CoreCommand::EnsureSession { session } => Some(session),
        CoreCommand::RecoverExecutionSession { session, .. }
        | CoreCommand::ReadmitAccountSession { session, .. } => Some(session.as_ref()),
        CoreCommand::CancelTurn { .. }
        | CoreCommand::Steer { .. }
        | CoreCommand::Prompt { .. }
        | CoreCommand::Cancel { .. }
        | CoreCommand::BtwAsk { .. }
        | CoreCommand::BtwCancel { .. }
        | CoreCommand::BtwDiscard { .. }
        | CoreCommand::CancelSubagent { .. }
        | CoreCommand::CancelAcpTerminal { .. }
        | CoreCommand::WrapUpHint { .. }
        | CoreCommand::Permission { .. }
        | CoreCommand::SetConfigOption { .. }
        | CoreCommand::DrainSession { .. }
        | CoreCommand::StopSession { .. }
        | CoreCommand::HibernateSession { .. }
        | CoreCommand::DrainCrashedWorker { .. }
        | CoreCommand::QuiesceAccountSession { .. }
        | CoreCommand::SetDesiredGeneration { .. }
        | CoreCommand::RollProvider { .. } => None,
    }
}

/// Exhaustive mutable extractor paired with [`command_start_session`].
pub(super) fn command_start_session_mut(
    command: &mut CoreCommand,
) -> Option<&mut crate::runtime_wire::StartSession> {
    match command {
        CoreCommand::EnsureSession { session } => Some(session),
        CoreCommand::RecoverExecutionSession { session, .. }
        | CoreCommand::ReadmitAccountSession { session, .. } => Some(session.as_mut()),
        CoreCommand::CancelTurn { .. }
        | CoreCommand::Steer { .. }
        | CoreCommand::Prompt { .. }
        | CoreCommand::Cancel { .. }
        | CoreCommand::BtwAsk { .. }
        | CoreCommand::BtwCancel { .. }
        | CoreCommand::BtwDiscard { .. }
        | CoreCommand::CancelSubagent { .. }
        | CoreCommand::CancelAcpTerminal { .. }
        | CoreCommand::WrapUpHint { .. }
        | CoreCommand::Permission { .. }
        | CoreCommand::SetConfigOption { .. }
        | CoreCommand::DrainSession { .. }
        | CoreCommand::StopSession { .. }
        | CoreCommand::HibernateSession { .. }
        | CoreCommand::DrainCrashedWorker { .. }
        | CoreCommand::QuiesceAccountSession { .. }
        | CoreCommand::SetDesiredGeneration { .. }
        | CoreCommand::RollProvider { .. } => None,
    }
}

pub(super) fn subagent_cancel_supported(shared: &Shared) -> bool {
    shared.machine_protocol >= crate::machine_protocol::SUBAGENT_CANCEL_PROTOCOL_VERSION
}

pub(super) fn terminal_cancel_supported(shared: &Shared) -> bool {
    shared.protocol.load(Ordering::Acquire)
        >= crate::runtime_wire::ACP_TERMINAL_CANCEL_PROTOCOL_VERSION
}

fn legacy_account_command_supported(shared: &Shared, command: &CoreCommand) -> bool {
    match command {
        CoreCommand::QuiesceAccountSession { .. }
        | CoreCommand::ReadmitAccountSession { .. }
        | CoreCommand::RollProvider {
            account_id: Some(_),
            ..
        } => false,
        CoreCommand::EnsureSession { session } => session.provider_account_id.is_default(),
        CoreCommand::RecoverExecutionSession { session, .. } => {
            session.provider_account_id.is_default()
        }
        // Stop/cancel remain available to fence a surviving worker on an old host.
        CoreCommand::StopSession { .. } | CoreCommand::Cancel { .. } => true,
        _ => command.session_id().is_none_or(|id| {
            shared
                .hub
                .session_info(id)
                .is_none_or(|info| info.meta.provider_account_id.is_default())
                && shared
                    .declarations
                    .lock()
                    .get(id)
                    .is_none_or(|session| session.provider_account_id.is_default())
        }),
    }
}

/// Return `Some(reason)` when `command` cannot be safely dispatched to this
/// Machine connection's negotiated Machine and Runtime protocols.
pub(super) fn command_unsupported_reason(
    shared: &Shared,
    command: &CoreCommand,
) -> Option<&'static str> {
    if shared.machine_protocol < crate::machine_protocol::SESSION_AGENTS_PROTOCOL_VERSION
        && (command_start_session(command)
            .is_some_and(|session| session.agent_no.unwrap_or(1) != 1)
            || matches!(command, CoreCommand::QuiesceAccountSession { agent_no, .. } if agent_no.unwrap_or(1) != 1))
    {
        return Some("machine_runtime_upgrade_required");
    }
    if let Some(reason) = account_admission_refusal(shared, command) {
        return Some(reason);
    }
    if command_start_session(command).is_some_and(|session| session.delegation_launch.is_some())
        && shared.protocol.load(Ordering::Acquire)
            < crate::runtime_wire::DELEGATION_LAUNCH_PROTOCOL_VERSION
    {
        return Some(DELEGATION_LAUNCH_UPGRADE_REASON);
    }
    if matches!(command, CoreCommand::DrainCrashedWorker { .. })
        && (shared.machine_protocol
            < crate::machine_protocol::CRASHED_WORKER_DRAIN_PROTOCOL_VERSION
            || shared.protocol.load(Ordering::Acquire)
                < crate::runtime_wire::CRASHED_WORKER_DRAIN_RUNTIME_PROTOCOL_VERSION)
    {
        return Some(SUBSCRIPTION_UPGRADE_REASON);
    }
    let planned = command_start_session(command).is_some_and(|session| session.mcp_plan.is_some());
    if planned
        && shared.protocol.load(Ordering::Acquire)
            < crate::runtime_wire::MCP_LAUNCH_PROTOCOL_VERSION
    {
        return Some(SUBSCRIPTION_UPGRADE_REASON);
    }
    if command_start_session(command)
        .is_some_and(|session| session.provider_credential_auth_generation.is_some())
        && shared.machine_protocol
            < crate::machine_protocol::NATIVE_CREDENTIAL_DONOR_PROTOCOL_VERSION
    {
        return Some(SUBSCRIPTION_UPGRADE_REASON);
    }
    let forking = match command {
        CoreCommand::EnsureSession { session } => session.native_fork.is_some(),
        CoreCommand::RecoverExecutionSession { session, .. } => session.native_fork.is_some(),
        _ => false,
    };
    if forking && !shared.native_fork_protocol {
        return Some(SUBSCRIPTION_UPGRADE_REASON);
    }
    let (
        has_subagent_policy,
        has_swarm_policy,
        has_workflow_agent_policy,
        requires_experiment_extensions,
    ) = command_start_session(command).map_or((false, false, false, false), |session| {
        (
            session.subagent_policy.is_some(),
            session.swarm_policy.is_some(),
            session.workflow_agent_policy.is_some(),
            session
                .extensions
                .as_ref()
                .and_then(|ext| ext.experiment.as_deref())
                .is_some_and(
                    crate::runtime_wire::ExperimentExtensionOverrides::requires_machine_delivery,
                ),
        )
    });
    let active_policies = usize::from(has_subagent_policy)
        + usize::from(has_swarm_policy)
        + usize::from(has_workflow_agent_policy);
    if active_policies > 1
        || (has_subagent_policy
            && shared.machine_protocol
                < crate::machine_protocol::SUBAGENT_LAUNCH_POLICY_PROTOCOL_VERSION)
        || (has_swarm_policy
            && shared.machine_protocol
                < crate::machine_protocol::SWARM_LAUNCH_POLICY_PROTOCOL_VERSION)
        || (has_workflow_agent_policy
            && shared.machine_protocol < crate::machine_protocol::WORKFLOWS_PROTOCOL_VERSION)
        || (matches!(command, CoreCommand::CancelSubagent { .. })
            && !subagent_cancel_supported(shared))
        || (matches!(command, CoreCommand::CancelAcpTerminal { .. })
            && !terminal_cancel_supported(shared))
    {
        return Some(SUBSCRIPTION_UPGRADE_REASON);
    }
    if requires_experiment_extensions
        && shared.machine_protocol < crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
    {
        return Some(EXPERIMENT_UPGRADE_REASON);
    }
    if shared.protocol.load(Ordering::Acquire)
        >= crate::runtime_wire::PROVIDER_ACCOUNT_PROTOCOL_VERSION
    {
        return None;
    }
    (!legacy_account_command_supported(shared, command)).then_some(SUBSCRIPTION_UPGRADE_REASON)
}

#[cfg(test)]
pub(super) fn command_supported(shared: &Shared, command: &CoreCommand) -> bool {
    command_unsupported_reason(shared, command).is_none()
}

/// Adapt an outbound `CoreCommand` right before wire serialization so older
/// Machines (`< EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION`) never receive the
/// `#[serde(deny_unknown_fields)]` `SessionExtensions::experiment` field.
///
/// Baseline-equivalent overrides (such as `v1_current` A/A assignments) are
/// omitted cleanly; non-baseline overrides fail closed.
pub(super) fn adapt_command_for_peer(
    shared: &Shared,
    command: &mut CoreCommand,
) -> Result<(), &'static str> {
    if shared.machine_protocol >= crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION {
        return Ok(());
    }
    if let Some(session) = command_start_session_mut(command)
        && let Some(extensions) = session.extensions.as_mut()
        && let Some(experiment) = extensions.experiment.as_deref()
    {
        if experiment.requires_machine_delivery() {
            return Err(EXPERIMENT_UPGRADE_REASON);
        }
        extensions.experiment = None;
    }
    Ok(())
}

fn account_admission_refusal(shared: &Shared, command: &CoreCommand) -> Option<&'static str> {
    if let Some(session) = command_start_session(command) {
        return shared
            .account_admission
            .lock()
            .check(
                shared.machine_protocol,
                &session.provider,
                &session.provider_account_id,
            )
            .err();
    }
    let credential = matches!(
        command,
        CoreCommand::Prompt { .. }
            | CoreCommand::Steer { .. }
            | CoreCommand::SetConfigOption { .. }
    ) || matches!(command, CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-"));
    if !credential {
        return None;
    }
    let meta = shared.hub.session_info(command.session_id()?)?.meta;
    shared
        .account_admission
        .lock()
        .check(
            shared.machine_protocol,
            &meta.provider,
            &meta.provider_account_id,
        )
        .err()
}

impl super::RemoteRuntime {
    pub fn attach_account_admission(
        &self,
        capabilities: crate::machine_protocol::account_admission::Capabilities,
    ) {
        *self.shared.account_admission.lock() = capabilities;
    }

    pub fn check_account_admission(
        &self,
        provider: &str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<(), String> {
        self.shared
            .account_admission
            .lock()
            .check(self.shared.machine_protocol, provider, account)
            .map_err(str::to_owned)
    }
}

pub(super) fn record_admission_refusal(
    shared: &Shared,
    session: &str,
    command: Option<&CoreCommand>,
    accepted: bool,
    reason: Option<&str>,
) {
    // Older Machines sent only this human-readable reason on the same ACK.
    let reason = reason.map(|reason| {
        if reason.starts_with("native conversation purge is in progress for account ") {
            "account_purge_in_progress"
        } else {
            reason
        }
    });
    if !accepted
        && matches!(command, Some(CoreCommand::EnsureSession { .. }))
        && matches!(
            reason,
            Some(
                "account_busy"
                    | "account_purge_in_progress"
                    | "broker_capability_missing"
                    | "containment_unavailable"
            )
        )
        && shared.hub.status(session) == Some(crate::core::Status::Starting)
    {
        shared.optimistic_revivals.lock().remove(session);
        shared.hub.set_status(
            session,
            crate::core::Status::Crashed,
            reason.map(str::to_owned),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use crate::core::Hub;
    use crate::machine_protocol::{
        EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION, MACHINE_PROTOCOL_VERSION,
        SWARM_LAUNCH_POLICY_PROTOCOL_VERSION, WORKFLOWS_PROTOCOL_VERSION,
    };
    use crate::remote_runtime::{
        Frame, FrameReader, PROTOCOL_VERSION, RemoteRuntime, StartSession, send_declarations,
        send_pending,
    };
    use crate::runtime_wire::{
        ExperimentExtensionOverrides, SESSION_EXTENSIONS_SCHEMA, SessionExtensions,
    };

    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacySessionExtensions {
        schema: u16,
        memory_tools: bool,
        memory_recall: bool,
    }

    fn runtime_with_machine_protocol(hub: Hub, machine_protocol: u16) -> Arc<RemoteRuntime> {
        let dir = tempfile::tempdir().unwrap();
        let runtime = RemoteRuntime::connecting(
            hub,
            "ovh".to_owned(),
            PathBuf::from("/tmp/cowboy-test.sock"),
            "gen-1".to_owned(),
            Arc::new(crate::provider_service::ProviderAuthService::open(dir.path()).unwrap()),
            machine_protocol,
            None,
            super::super::account_gate::Gates::open_for_test(),
        );
        runtime
            .shared
            .protocol
            .store(PROTOCOL_VERSION, Ordering::Release);
        runtime
    }

    #[test]
    fn native_purge_ensure_refusal_projects_retryable_start_failure() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "antigravity".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let runtime = runtime_with_machine_protocol(hub.clone(), MACHINE_PROTOCOL_VERSION);
        let session = session_with_experiment("s", baseline_default_profile());
        let command = CoreCommand::EnsureSession { session };
        for reason in [
            "account_purge_in_progress",
            "native conversation purge is in progress for account example",
        ] {
            hub.set_status("s", crate::core::Status::Starting, None);
            record_admission_refusal(&runtime.shared, "s", Some(&command), false, Some(reason));
            assert_eq!(hub.status("s"), Some(crate::core::Status::Crashed));
            assert_eq!(
                hub.latest_crash_detail("s").as_deref(),
                Some("account_purge_in_progress")
            );
        }
    }

    fn session_with_experiment(
        session_id: &str,
        experiment: ExperimentExtensionOverrides,
    ) -> StartSession {
        let mut launch: StartSession = serde_json::from_value(serde_json::json!({
            "session_id": session_id,
            "provider": "antigravity",
            "cwd": "/tmp",
            "generation": "gen-1"
        }))
        .unwrap();
        launch.extensions = Some(SessionExtensions {
            schema: SESSION_EXTENSIONS_SCHEMA,
            memory_tools: true,
            memory_recall: true,
            experiment: Some(Box::new(experiment)),
        });
        launch
    }

    fn baseline_v1_current() -> ExperimentExtensionOverrides {
        ExperimentExtensionOverrides {
            cowboy_mcp_profile: Some("v1_current".to_owned()),
            cowboy_mcp_catalog_digest: Some(
                crate::runtime_wire::CANONICAL_V1_CURRENT_CATALOG_DIGEST.to_owned(),
            ),
            cowboy_mcp_min_shim_version: Some("0.1.0".to_owned()),
            ..Default::default()
        }
    }

    fn baseline_default_profile() -> ExperimentExtensionOverrides {
        ExperimentExtensionOverrides {
            cowboy_mcp_profile: Some("default".to_owned()),
            cowboy_mcp_catalog_digest: Some(
                crate::runtime_wire::CANONICAL_DEFAULT_CATALOG_DIGEST.to_owned(),
            ),
            cowboy_mcp_min_shim_version: Some("0.1.0".to_owned()),
            ..Default::default()
        }
    }

    fn non_baseline_v2_compact() -> ExperimentExtensionOverrides {
        ExperimentExtensionOverrides {
            cowboy_mcp_profile: Some("v2_compact".to_owned()),
            cowboy_mcp_catalog_digest: Some("sha256:compact".to_owned()),
            cowboy_mcp_min_shim_version: Some("0.1.0".to_owned()),
            ..Default::default()
        }
    }

    fn non_baseline_direct_matrix() -> ExperimentExtensionOverrides {
        ExperimentExtensionOverrides {
            memory_surface_id: Some("direct_v1".to_owned()),
            memory_mcp_path: Some("/mcp/direct".to_owned()),
            ..Default::default()
        }
    }

    fn sample_recovery() -> crate::execution_environment::RecoveryV1 {
        let previous = crate::execution_environment::fixture().decode().unwrap();
        crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".to_owned(),
            operation_id: "op-1".to_owned(),
            previous,
        }
    }

    fn sample_readmit_binding() -> crate::provider_account::PreparedBinding {
        let id = uuid::Uuid::new_v4().to_string();
        serde_json::from_value(serde_json::json!({
            "operation": "move",
            "stopped": {
                "request": { "session_id": "daily-ai", "account_id": id, "stop_command_id": "stop" },
                "launch_id": uuid::Uuid::new_v4()
            },
            "target": {
                "account_id": id,
                "provider_id": "antigravity",
                "request_id": "login",
                "generation": 2,
                "method": "native",
                "provider_version": "0.2.58",
                "generation_digest": "digest",
                "auth_contract_fingerprint": "fixture",
                "identity": { "authority": "fixture", "subject": "private", "tenant": null }
            }
        }))
        .unwrap()
    }

    #[test]
    fn baseline_experiment_strips_cleanly_for_pre_62_machines_across_all_launch_variants() {
        for protocol in [
            SWARM_LAUNCH_POLICY_PROTOCOL_VERSION,
            WORKFLOWS_PROTOCOL_VERSION,
        ] {
            let runtime = runtime_with_machine_protocol(Hub::new(), protocol);
            for overrides in [baseline_v1_current(), baseline_default_profile()] {
                let session = session_with_experiment("daily-ai", overrides);
                let recovery = sample_recovery();
                let readmit_binding = sample_readmit_binding();

                for mut cmd in [
                    CoreCommand::EnsureSession {
                        session: session.clone(),
                    },
                    CoreCommand::RecoverExecutionSession {
                        session: Box::new(session.clone()),
                        intent: Box::new(recovery),
                        command_id: "rec-1".to_owned(),
                    },
                    CoreCommand::ReadmitAccountSession {
                        session: Box::new(session.clone()),
                        binding: Box::new(readmit_binding),
                        command_id: "readmit-1".to_owned(),
                    },
                ] {
                    assert_eq!(command_unsupported_reason(&runtime.shared, &cmd), None);
                    adapt_command_for_peer(&runtime.shared, &mut cmd).unwrap();
                    let adapted = command_start_session(&cmd).unwrap();
                    assert!(adapted.extensions.as_ref().unwrap().experiment.is_none());
                    let wire = serde_json::to_value(adapted.extensions.as_ref().unwrap()).unwrap();
                    assert!(wire.get("experiment").is_none());
                    let legacy: LegacySessionExtensions = serde_json::from_value(wire).unwrap();
                    assert_eq!(legacy.schema, SESSION_EXTENSIONS_SCHEMA);
                    assert!(legacy.memory_tools);
                    assert!(legacy.memory_recall);
                }
            }
        }
    }

    #[test]
    fn non_baseline_experiment_fails_closed_below_protocol_62_and_passes_at_62() {
        for overrides in [non_baseline_v2_compact(), non_baseline_direct_matrix()] {
            let legacy = runtime_with_machine_protocol(Hub::new(), WORKFLOWS_PROTOCOL_VERSION);
            let mut cmd = CoreCommand::EnsureSession {
                session: session_with_experiment("s-exp", overrides.clone()),
            };
            assert_eq!(
                command_unsupported_reason(&legacy.shared, &cmd),
                Some(EXPERIMENT_UPGRADE_REASON)
            );
            assert_eq!(
                adapt_command_for_peer(&legacy.shared, &mut cmd),
                Err(EXPERIMENT_UPGRADE_REASON)
            );

            let current = runtime_with_machine_protocol(Hub::new(), MACHINE_PROTOCOL_VERSION);
            const {
                assert!(MACHINE_PROTOCOL_VERSION >= EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION);
            }
            assert_eq!(command_unsupported_reason(&current.shared, &cmd), None);
            adapt_command_for_peer(&current.shared, &mut cmd).unwrap();
            assert_eq!(
                command_start_session(&cmd)
                    .unwrap()
                    .extensions
                    .as_ref()
                    .unwrap()
                    .experiment
                    .as_deref(),
                Some(&overrides)
            );
        }
    }

    #[tokio::test]
    async fn pre_62_wire_send_strips_baseline_and_blocks_non_baseline_without_emitting_experiment()
    {
        let hub = Hub::new();
        hub.pin_test_runtime("antigravity=ovh");
        for id in ["daily-ai", "treat-1"] {
            hub.create_session(crate::core::SessionRegistration {
                id: id.to_owned(),
                provider: "antigravity".to_owned(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_auth_generation: None,
                provider_behavior: None,
                machine_id: "ovh".to_owned(),
                workspace_id: None,
                workspace_name: None,
                workspace_source_path: None,
                execution_binding: None,
                cwd: "/tmp".to_owned(),
                title: id.to_owned(),
                origin: crate::core::SessionOrigin::Web,
                system: false,
                owner_user_id: None,
                owner_username: None,
            });
        }
        let runtime =
            runtime_with_machine_protocol(hub.clone(), SWARM_LAUNCH_POLICY_PROTOCOL_VERSION);

        // 1. Baseline A/A session (like daily ai on OVH protocol 59) serializes cleanly
        // without the unknown `experiment` key, while keeping its declaration intact.
        let baseline_session = session_with_experiment("daily-ai", baseline_v1_current());
        runtime
            .shared
            .declarations
            .lock()
            .insert("daily-ai".to_owned(), baseline_session.clone());
        let mut decl_bytes = Vec::new();
        send_declarations(&runtime.shared, &mut decl_bytes)
            .await
            .unwrap();
        let mut reader = FrameReader::new(decl_bytes.as_slice());
        let Some(Frame::CoreCommand {
            command: CoreCommand::EnsureSession { session: sent },
        }) = reader.next().await.unwrap()
        else {
            panic!("expected stripped EnsureSession declaration");
        };
        assert!(sent.extensions.as_ref().unwrap().experiment.is_none());
        let wire_ext = serde_json::to_value(sent.extensions.as_ref().unwrap()).unwrap();
        assert!(wire_ext.get("experiment").is_none());
        assert!(serde_json::from_value::<LegacySessionExtensions>(wire_ext).is_ok());
        // Cached declaration preserves the full override for future protocol-62 reconnects.
        assert_eq!(
            runtime
                .shared
                .declarations
                .lock()
                .get("daily-ai")
                .and_then(|s| s.extensions.as_ref())
                .and_then(|e| e.experiment.as_deref()),
            Some(&baseline_v1_current())
        );

        // 2. Non-baseline treatment session on protocol 59 never writes a frame onto the wire.
        let mut rx = hub.subscribe();
        let treatment_session = session_with_experiment("treat-1", non_baseline_v2_compact());
        runtime.shared.declarations.lock().clear();
        runtime
            .shared
            .declarations
            .lock()
            .insert("treat-1".to_owned(), treatment_session.clone());
        let mut blocked_decl = Vec::new();
        send_declarations(&runtime.shared, &mut blocked_decl)
            .await
            .unwrap();
        assert!(blocked_decl.is_empty());
        let err_msg = rx.try_recv().expect("expected upgrade error broadcast");
        assert!(
            serde_json::to_string(err_msg.outbound())
                .unwrap()
                .contains(EXPERIMENT_UPGRADE_REASON)
        );

        runtime.queue(
            "ensure:treat-1".to_owned(),
            CoreCommand::EnsureSession {
                session: treatment_session,
            },
        );
        let mut pending_bytes = Vec::new();
        send_pending(&runtime.shared, &mut pending_bytes)
            .await
            .unwrap();
        assert!(pending_bytes.is_empty());
    }
}
