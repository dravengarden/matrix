//! Per-frame handling for one authenticated Machine connection: inventory
//! tracking, event dispatch, and off-loop managed calls and memory relays.

use std::ops::ControlFlow;

use super::*;
use crate::machine_control::ConnectionToken;
use crate::machine_protocol::{
    ComponentInventory, MachineEvent, MachineFrame, MachineWorkspace, PluginInventory,
    WorkspaceRootIdentity,
};

/// Construct an [`EgressBridge`] seeded with the live placement policy revision
/// and the Machine's reported Provider generation digest.
pub(super) fn new_egress_bridge(
    state: &AppState,
    connection: &ConnectionToken,
    handshake: &MachineHandshake,
) -> crate::supervisor::p10::EgressBridge {
    let policy_revision = crate::supervisor::p10::numeric_policy_revision(
        &state.project_placement.snapshot().revision,
    );
    let initial_generation = handshake.plugins_reported.then(|| {
        crate::supervisor::p10::plugin_inventory_generation_digest(&handshake.hello.plugins)
    });
    crate::supervisor::p10::EgressBridge::new_with_state(
        connection.machine_id(),
        connection.epoch(),
        connection.retirement_fence(),
        handshake.signing_public_key.clone(),
        policy_revision,
        initial_generation,
    )
}

/// The latest component, workspace and plugin inventory this connection has
/// reported, seeded from its hello.
pub struct MachineInventory {
    components: Vec<ComponentInventory>,
    workspaces: Vec<MachineWorkspace>,
    workspace_identities: Vec<WorkspaceRootIdentity>,
    workspace_revision: Option<String>,
    workspace_owner: Option<crate::machine_protocol::projects::Owner>,
    providers: Vec<PluginInventory>,
    plugins_reported: bool,
}

impl MachineInventory {
    pub fn from_hello(
        hello: &crate::machine_protocol::MachineHello,
        plugins_reported: bool,
    ) -> Self {
        Self {
            components: hello.components.clone(),
            workspaces: hello.workspaces.clone(),
            workspace_identities: hello.workspace_identities.clone(),
            workspace_revision: hello.workspace_revision.clone(),
            workspace_owner: hello.workspace_owner,
            providers: hello.plugins.clone(),
            plugins_reported,
        }
    }
}

/// What one connection's frame handlers share with its read loop.
pub struct MachineLink<'a> {
    pub state: &'a Arc<AppState>,
    pub hello: &'a crate::machine_protocol::MachineHello,
    pub liveness: &'a super::MachineLivenessHandle,
    pub usage_tx: &'a mpsc::Sender<UsageBatchJob>,
    pub connection: &'a ConnectionToken,
    pub machine_write_tx: &'a mpsc::UnboundedSender<Message>,
    pub execution_calls: &'a Arc<tokio::sync::Semaphore>,
    pub lanes: &'a Arc<crate::machine_lanes::LaneSet<Message>>,
    pub(super) runtime_write_tx: &'a DeliverySender<RuntimePacket>,
    pub(super) pending: VecDeque<PendingDelivery<'a>>,
}

impl MachineLink<'_> {
    /// Handles one decoded frame without blocking on database I/O. `Break`
    /// ends the connection.
    pub fn handle_frame(
        &mut self,
        inventory: &mut MachineInventory,
        heartbeat_watchdog: &mut MachineHeartbeatWatchdog,
        frame: MachineFrame,
    ) -> ControlFlow<()> {
        let Self {
            state,
            hello,
            liveness,
            usage_tx,
            connection,
            ..
        } = &*self;
        let result = match frame {
            MachineFrame::Heartbeat { .. } => {
                heartbeat_watchdog.observe_at(std::time::Instant::now());
                liveness.touch();
                Ok(())
            }
            MachineFrame::Event {
                event:
                    MachineEvent::Inventory {
                        components,
                        workspaces,
                        workspace_identities,
                        workspace_revision,
                        workspace_owner,
                        ..
                    },
            } => {
                self.record_inventory(
                    inventory,
                    components,
                    workspaces,
                    workspace_identities,
                    workspace_revision,
                    workspace_owner,
                );
                Ok(())
            }
            MachineFrame::Event {
                event:
                    MachineEvent::PluginInventory {
                        plugins,
                        observed_at_ms,
                    },
            } => {
                self.record_plugin_inventory(inventory, plugins, observed_at_ms);
                Ok(())
            }
            MachineFrame::Event {
                event:
                    MachineEvent::ProviderUsageBatch {
                        producer_id,
                        first_sequence,
                        last_sequence,
                        events,
                    },
            } => {
                let job = UsageBatchJob {
                    current_providers: inventory.providers.clone(),
                    producer_id,
                    first_sequence,
                    last_sequence,
                    events,
                };
                if usage_tx.try_send(job).is_err() {
                    tracing::debug!(
                        machine = %hello.machine_id,
                        "provider usage queue saturated; leaving batch unacknowledged for Machine retry"
                    );
                }
                Ok(())
            }
            MachineFrame::Event {
                event: MachineEvent::NativeProfileCompleted { profile },
            } => {
                let completion_state = Arc::clone(state);
                let completion_connection = (*connection).clone();
                tokio::spawn(async move {
                    if let Err(code) = provider_accounts::login::accept_native_completion(
                        &completion_state.accounts,
                        &completion_connection,
                        &profile,
                    )
                    .await
                    {
                        // Do not log account identity or let rejected events
                        // overwrite another request's legitimate status.
                        tracing::warn!(%code, "native Provider completion was not recorded");
                    }
                });
                liveness.touch();
                Ok(())
            }
            MachineFrame::Event {
                event:
                    MachineEvent::ServiceAuthCandidate {
                        request_id,
                        provider_id,
                        account_id,
                        native_identity,
                        auth_method,
                        provider_version,
                        generation_digest,
                        auth_contract_fingerprint,
                        portable_schema,
                        bundle,
                        account_label,
                    },
            } => accept_machine_service_auth_candidate(
                state,
                hello,
                liveness,
                request_id,
                provider_id,
                account_id,
                native_identity,
                auth_method,
                provider_version,
                generation_digest,
                auth_contract_fingerprint,
                portable_schema,
                bundle,
                account_label,
            ),
            MachineFrame::Event {
                event:
                    MachineEvent::ProviderAuthRefreshCandidate {
                        native_identity,
                        request_id,
                        provider_id,
                        account_id,
                        expected_generation,
                        provider_version,
                        generation_digest,
                        auth_contract_fingerprint,
                        portable_schema,
                        auth_method,
                        bundle,
                    },
            } => accept_machine_auth_refresh_candidate(
                state,
                hello,
                liveness,
                &inventory.providers,
                native_identity,
                request_id,
                provider_id,
                account_id,
                expected_generation,
                provider_version,
                generation_digest,
                auth_contract_fingerprint,
                portable_schema,
                auth_method,
                bundle,
            ),
            MachineFrame::Event {
                event:
                    MachineEvent::ManagedCall {
                        request_id,
                        grant,
                        action,
                    },
            } => {
                self.spawn_managed_call(request_id, grant, *action);
                return ControlFlow::Continue(());
            }
            MachineFrame::Event {
                event:
                    MachineEvent::MemoryRelayRequest {
                        request_id,
                        session_id,
                        agent_no,
                        request,
                    },
            } => {
                self.spawn_memory_relay(request_id, session_id, agent_no, request);
                return ControlFlow::Continue(());
            }
            MachineFrame::Event {
                event:
                    MachineEvent::MemoryRelayResponse {
                        request_id,
                        response,
                    },
            } => {
                state
                    .memory_relay()
                    .complete(&hello.machine_id, &request_id, response);
                return ControlFlow::Continue(());
            }
            MachineFrame::Event { event } => {
                self.record_remote_event(event);
                Ok(())
            }
            MachineFrame::Runtime { frame } => return self.route_runtime_frame(frame),
            _ => return ControlFlow::Continue(()),
        };
        if let Err(error) = result {
            tracing::warn!(%error, machine = %hello.machine_id, "updating Machine state");
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    fn record_custody_removal(&self, event: &MachineEvent) -> bool {
        let MachineEvent::ProviderCustodyRemoved {
            provider_id,
            account_id,
            auth_generation,
            allowed,
        } = event
        else {
            return false;
        };
        if self.state.machine_control.is_current(self.connection) {
            provider_auth_flow::reconciler::observe_custody_removal(
                &self.state.provider_auth,
                self.connection.machine_id(),
                account_id,
                provider_id,
                *auth_generation,
                *allowed,
            );
        }
        true
    }

    fn record_remote_event(&self, event: MachineEvent) {
        if self.record_custody_removal(&event) {
            return;
        }
        if let MachineEvent::BackgroundCommandCapability { capability, .. } = event {
            self.state
                .machine_control
                .set_background_commands_capability(self.connection, Some(capability));
            return;
        }
        if let MachineEvent::BackgroundCommandProgress {
            session_id,
            command_id,
            total_bytes,
            output_evicted,
        } = event
        {
            let state = Arc::clone(self.state);
            let machine = self.connection.machine_id().to_owned();
            tokio::spawn(async move {
                crate::server::session_tasks::report_output(
                    &state,
                    &machine,
                    &session_id,
                    &command_id,
                    total_bytes,
                    output_evicted,
                )
                .await;
            });
            return;
        }
        if let MachineEvent::BackgroundCommandTerminal { report } = event {
            let bg_state = Arc::clone(self.state);
            let source_machine_id = self.connection.machine_id().to_owned();
            tokio::spawn(async move {
                let _ = crate::server::background_commands::handle_terminal_report(
                    &bg_state,
                    &source_machine_id,
                    *report,
                    true,
                )
                .await;
            });
            return;
        }
        if let MachineEvent::WorkflowCapability { capability, .. } = event {
            self.state
                .machine_control
                .set_workflows_capability(self.connection, Some(capability));
            return;
        }
        if let MachineEvent::WorkflowTerminal { report } = event {
            let wf_state = Arc::clone(self.state);
            let source_machine_id = self.connection.machine_id().to_owned();
            tokio::spawn(async move {
                crate::server::workflows::handle_terminal_report(
                    &wf_state,
                    &source_machine_id,
                    *report,
                )
                .await;
            });
            return;
        }
        if let MachineEvent::WorkflowRpc {
            workflow_id,
            run_incarnation,
            rpc_id,
            request,
        } = event
        {
            let wf_state = Arc::clone(self.state);
            let source_machine_id = self.connection.machine_id().to_owned();
            tokio::spawn(async move {
                crate::server::workflows::rpc::handle_workflow_rpc(
                    wf_state,
                    source_machine_id,
                    workflow_id,
                    run_incarnation,
                    rpc_id,
                    *request,
                )
                .await;
            });
            return;
        }
        self.fail_signed_out_login(&event);
        if let MachineEvent::AdapterResponse {
            ref request_id,
            accepted: true,
            ..
        } = event
            && let Some(target_seq) = self.liveness.pending_inventory_seq()
            && let Some(mut claim) = self
                .state
                .machine_control
                .claim_deferred_inventory_waiter(self.connection, request_id)
        {
            let MachineEvent::AdapterResponse {
                accepted,
                payload,
                detail,
                refusal,
                ..
            } = event
            else {
                unreachable!()
            };
            let wait_state = Arc::clone(self.state);
            let wait_connection = (*self.connection).clone();
            let wait_liveness = (*self.liveness).clone();
            tokio::spawn(async move {
                tokio::select! {
                    () = claim.cancelled() => {}
                    committed = wait_liveness.wait_inventory_committed(target_seq) => {
                        if committed {
                            claim.complete_adapter(
                                &wait_state.machine_control,
                                &wait_connection,
                                accepted,
                                payload,
                                detail,
                                refusal,
                            );
                        } else {
                            claim.abort(&wait_state.machine_control, &wait_connection);
                        }
                    }
                }
            });
        } else {
            self.state
                .machine_control
                .record_remote(self.connection, event);
        }
        self.liveness.touch();
    }

    fn record_inventory(
        &self,
        inventory: &mut MachineInventory,
        components: Vec<ComponentInventory>,
        workspaces: Option<Vec<MachineWorkspace>>,
        workspace_identities: Option<Vec<WorkspaceRootIdentity>>,
        workspace_revision: Option<String>,
        workspace_owner: Option<crate::machine_protocol::projects::Owner>,
    ) {
        let Self {
            state,
            hello,
            liveness,
            connection,
            ..
        } = self;
        inventory.components = components;
        if workspaces.is_some() {
            inventory.workspace_owner = workspace_owner;
        }
        apply_workspace_inventory(
            &mut inventory.workspaces,
            &mut inventory.workspace_identities,
            &mut inventory.workspace_revision,
            workspaces,
            workspace_identities,
            workspace_revision,
        );
        state.machine_control.record_remote(
            connection,
            MachineEvent::Inventory {
                components: inventory.components.clone(),
                workspaces: Some(inventory.workspaces.clone()),
                workspace_identities: Some(inventory.workspace_identities.clone()),
                workspace_revision: inventory.workspace_revision.clone(),
                workspace_owner: inventory.workspace_owner,
                observed_at_ms: now_ms(),
            },
        );
        let mut seen = serde_json::json!({
            "components": &inventory.components,
            "provider_contracts": &hello.provider_contracts,
            "plugin_contracts": &hello.plugin_contracts,
            "workspaces": &inventory.workspaces,
            "workspace_revision": &inventory.workspace_revision,
            "workspace_owner": &inventory.workspace_owner,
            "capacity": &hello.capacity,
        });
        if inventory.plugins_reported
            && let (Some(map), Ok(providers_val)) = (
                seen.as_object_mut(),
                serde_json::to_value(&inventory.providers),
            )
        {
            map.insert("providers".to_owned(), providers_val);
        }
        liveness.queue_inventory(seen, None);
    }

    fn record_plugin_inventory(
        &self,
        inventory: &mut MachineInventory,
        plugins: Vec<PluginInventory>,
        observed_at_ms: i64,
    ) {
        let Self {
            state,
            hello,
            liveness,
            connection,
            ..
        } = self;
        inventory.providers = plugins;
        inventory.plugins_reported = true;
        let gen_digest =
            crate::supervisor::p10::plugin_inventory_generation_digest(&inventory.providers);
        crate::supervisor::p10::global_egress_tracker()
            .note_generation_change(&hello.machine_id, &gen_digest);
        state.machine_control.record_remote(
            connection,
            MachineEvent::PluginInventory {
                plugins: inventory.providers.clone(),
                observed_at_ms,
            },
        );
        let seen = serde_json::json!({
            "components": &inventory.components,
            "plugins": &inventory.providers,
            "provider_contracts": &hello.provider_contracts,
            "plugin_contracts": &hello.plugin_contracts,
            "workspaces": &inventory.workspaces,
            "workspace_revision": &inventory.workspace_revision,
            "workspace_owner": &inventory.workspace_owner,
            "capacity": &hello.capacity,
        });
        let contradicted = provider_auth_flow::reconciler::snapshot_contradicted_deliveries(
            state,
            &hello.machine_id,
            &inventory.providers,
        );
        liveness.queue_inventory(seen, Some(contradicted));
    }

    /// Handled off the read loop: the reply travels on this same connection
    /// and the action may wait for a bounded interval.
    fn spawn_managed_call(
        &self,
        request_id: String,
        grant: crate::managed_calls::protocol::Grant,
        action: crate::managed_calls::protocol::Action,
    ) {
        if let crate::managed_calls::protocol::Action::Mcp { request } = &action
            && matches!(
                request.action,
                crate::mcp_binding::RelayAction::Close { .. }
            )
        {
            let response = super::super::mcp_bindings::relay::close(
                self.state,
                self.connection,
                &grant,
                request,
            );
            self.reply_managed_call(request_id, response);
            return;
        }
        let call_state = Arc::clone(self.state);
        let call_connection = self.connection.clone();
        let outgoing = self.machine_write_tx.clone();
        let permit = Arc::clone(self.execution_calls).try_acquire_owned();
        let result_grant = matches!(
            action,
            crate::managed_calls::protocol::Action::Result { .. }
        )
        .then(|| grant.clone());
        tokio::spawn(async move {
            let mut response = if let Ok(_permit) = permit {
                managed_calls::handle(&call_state, &call_connection, grant, action).await
            } else {
                serde_json::json!({"schema":1,"state":"error",
                    "error":{"code":"capacity","admission":"not_submitted"}})
            };
            // Round 3 #3: re-verify the worker grant right before queueing a
            // successful direct Result reply so a revoked/replaced worker never
            // receives a terminal result (while keeping direct gateway reads
            // strictly non-consuming).
            if let Some(grant) = result_grant
                && response.get("state").and_then(serde_json::Value::as_str) != Some("error")
                && managed_calls::authorize(&call_state, &call_connection, &grant).is_err()
            {
                response = serde_json::json!({"schema":1,"state":"error",
                    "error":{"code":"permission_denied","admission":"not_submitted"}});
            }
            if call_state.machine_control.is_current(&call_connection) {
                let _ = queue_machine_json(
                    &outgoing,
                    &MachineFrame::Command {
                        command: crate::machine_protocol::MachineCommand::ManagedCallReply {
                            request_id,
                            response,
                        },
                    },
                );
            }
        });
    }

    fn reply_managed_call(&self, request_id: String, response: serde_json::Value) {
        if self.state.machine_control.is_current(self.connection) {
            let _ = queue_machine_json(
                self.machine_write_tx,
                &MachineFrame::Command {
                    command: crate::machine_protocol::MachineCommand::ManagedCallReply {
                        request_id,
                        response,
                    },
                },
            );
        }
    }

    /// Off the read loop, like a managed call: a slow home Machine must not
    /// hold this connection. An exhausted budget is an ordinary unavailable
    /// answer.
    fn spawn_memory_relay(
        &self,
        request_id: String,
        session_id: String,
        agent_no: Option<u32>,
        request: crate::machine_protocol::memory_relay::Request,
    ) {
        let relay_state = Arc::clone(self.state);
        let relay_connection = self.connection.clone();
        let relay_machine = self.hello.machine_id.clone();
        let outgoing = self.machine_write_tx.clone();
        let permit = self.state.extensions.memory.try_admit();
        tokio::spawn(async move {
            let response = if let Some(_permit) = permit {
                memory_relay::handle(&relay_state, &relay_machine, &session_id, agent_no, request)
                    .await
            } else {
                crate::machine_protocol::memory_relay::Response::unavailable()
            };
            if relay_state.machine_control.is_current(&relay_connection) {
                let _ = queue_machine_json(
                    &outgoing,
                    &MachineFrame::Command {
                        command: crate::machine_protocol::MachineCommand::MemoryRelayReply {
                            request_id,
                            response,
                        },
                    },
                );
            }
        });
    }

    /// A terminal login state from this Machine fails the matching pending
    /// Provider authentication it was executing.
    fn fail_signed_out_login(&self, event: &MachineEvent) {
        let state = self.state;
        if let MachineEvent::LoginState {
            request_id,
            provider,
            state: auth_state,
            ..
        } = event
            && matches!(
                auth_state,
                crate::machine_protocol::AuthState::SignedOut
                    | crate::machine_protocol::AuthState::Unsupported
                    | crate::machine_protocol::AuthState::Error
            )
        {
            let executors = state.provider_auth_executors.lock();
            if let Some(executor) = executors.get(request_id).filter(|executor| {
                executor.machine_id == self.hello.machine_id
                    && executor.provider_id == *provider
                    && !executor.promotion_started
                    && executor.active(&state.machine_control, now_ms())
            }) && let Some(scope) = executor.auth_scope(&state.accounts)
            {
                scope.fail_authentication(provider, request_id);
            }
        }
    }

    fn route_runtime_frame(&mut self, frame: crate::runtime_wire::Frame) -> ControlFlow<()> {
        if matches!(
            frame,
            crate::runtime_wire::Frame::PostEditInspectRequest { .. }
                | crate::runtime_wire::Frame::PostEditInspectReply { .. }
        ) {
            tracing::warn!(
                machine = %self.hello.machine_id,
                "dropping local-only post-edit diagnostic frame from primary Machine WebSocket"
            );
            return ControlFlow::Continue(());
        }
        if let crate::runtime_wire::Frame::ExecutionRequest { request } = frame {
            machine_lanes::spawn_execution_request(
                self.state,
                self.connection,
                &self.hello.machine_id,
                self.execution_calls,
                request,
                machine_lanes::ReplyRoute {
                    primary: self.machine_write_tx.clone(),
                    lanes: Arc::clone(self.lanes),
                },
            );
            return ControlFlow::Continue(());
        }
        self.pending
            .push_back(Box::pin(queue_runtime_packet(self.runtime_write_tx, frame)));
        ControlFlow::Continue(())
    }
}
