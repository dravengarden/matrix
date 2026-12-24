//! Recoverable Controller-to-Machine advance driver. S1 invokes it only from
//! the test harness; no user-facing RPC or background job starts an advance.
use crate::{
    core::Hub,
    machine_control::{AgentRequest, MachineControl},
    machine_protocol::{
        DIRECT_ERA_FENCE_PROTOCOL_VERSION,
        session_agents::{self, Outcome},
    },
    model::SessionMeta,
    session_agent_key::SessionAgentKey,
    store::{
        Store,
        session_agents::advance::{AdvanceRecord, AgentRef, Target},
    },
};
use anyhow::{Context as _, Result, ensure};

/// Lifecycle admission is supplied by Supervisor without making the runtime
/// transport depend on the lifecycle implementation.
pub trait AgentAdvanceAdmission: Sync {
    fn reserve_session_agent_advance(&self, session: &str, op: &str)
    -> Result<SessionMeta, String>;
}

pub struct AgentAdvanceDriver<'a> {
    pub hub: &'a Hub,
    pub supervisor: &'a dyn AgentAdvanceAdmission,
    pub store: &'a Store,
    pub machine: &'a MachineControl,
}

pub enum AgentAdvanceAction {
    Begin {
        target: Box<Target>,
        execution_jsonrpc: bool,
    },
    Resume,
    Abort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentAdvanceResult {
    Committed,
    Aborted,
}

fn reference(meta: &SessionMeta) -> AgentRef {
    AgentRef {
        agent_no: meta.active_agent_no,
        provider: meta.provider.clone(),
        provider_account_id: meta.provider_account_id.as_str().into(),
    }
}

fn wire(reference: &AgentRef) -> Result<session_agents::AgentRef> {
    Ok(session_agents::AgentRef {
        agent_no: reference.agent_no,
        provider: reference.provider.clone(),
        provider_account_id: reference
            .provider_account_id
            .parse()
            .map_err(anyhow::Error::msg)?,
    })
}

async fn flush(hub: &Hub, session: &str) -> Result<()> {
    if hub.has_store_writer() {
        let rx = hub
            .store_barrier_for(&[session])
            .context("advance store barrier unavailable")?;
        let ack = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
            .await??
            .map_err(anyhow::Error::msg)?;
        ensure!(ack, "advance store barrier unconfirmed");
    }
    Ok(())
}

/// Placement belongs to the session. In particular, this method never emits
/// an execution Close request; a split keeper must remain alive across agents.
pub fn retain_split_binding(
    meta: &SessionMeta,
    target: &mut Target,
    execution_jsonrpc: bool,
) -> Result<bool> {
    let Some(record) = &meta.execution_binding else {
        return Ok(false);
    };
    let Ok(binding) = record.decode() else {
        return Ok(false);
    };
    let behavior: cowboy_provider_sdk::ProviderBehaviorContract =
        serde_json::from_value(target.behavior.clone().context("target behavior missing")?)?;
    ensure!(
        execution_jsonrpc
            && behavior
                .execution
                .as_ref()
                .is_some_and(|execution| execution.accepts(
                    binding.environment.protocol,
                    &binding.environment.executor_digest
                )),
        "target Provider cannot accept the split execution binding"
    );
    target.binding = Some(record.record().clone());
    Ok(true)
}

fn validate_colocated_scope(
    meta: &SessionMeta,
    account: &crate::provider_account::ProviderAccountId,
    pending: &crate::execution_environment::ColocatedPendingV1,
) -> Result<()> {
    ensure!(
        pending.session_id == meta.id
            && pending.machine_id == meta.machine_id
            && meta.workspace_id.as_deref() == Some(&pending.workspace_id)
            && meta.workspace_source_path.as_deref() == Some(&pending.source_path)
            && &pending.account_id == account,
        "colocated advance intent scope mismatch"
    );
    Ok(())
}

impl AgentAdvanceDriver<'_> {
    async fn prepare_target(
        &self,
        meta: &SessionMeta,
        target: &mut Target,
        execution_jsonrpc: bool,
    ) -> Result<()> {
        ensure!(
            target.identity.agent_no > 0 && target.identity.agent_no != meta.active_agent_no,
            "invalid target agent identity"
        );
        let target_account = wire(&target.identity)?.provider_account_id;
        if retain_split_binding(meta, target, execution_jsonrpc)? {
            return Ok(());
        }
        ensure!(
            meta.execution_binding
                .as_ref()
                .is_none_or(|binding| binding.colocated().is_some()),
            "unresolved execution placement prevents agent advance"
        );
        if target.identity.provider != "antigravity" {
            target.binding = None;
            return Ok(());
        }
        if let Some(record) = &meta.execution_binding {
            let binding = record
                .colocated()
                .context("unrecognized advance placement")?;
            let rebound = binding
                .rebind_account(&target_account)
                .map_err(anyhow::Error::msg)?;
            validate_colocated_scope(meta, &target_account, &rebound.pending)?;
            ensure!(
                rebound.accepts_launch(
                    &target.identity.provider,
                    &meta.id,
                    &target_account,
                    &meta.cwd
                ),
                "colocated rebind mismatch"
            );
            target.binding = Some(serde_json::to_value(rebound)?);
            return Ok(());
        }
        let key = SessionAgentKey::new(&meta.id, target.identity.agent_no);
        if let Some(value) = self.store.retained_agent_binding(&key).await? {
            let record = crate::execution_environment::ExecutionBinding::from_record(value.clone());
            let binding = record
                .colocated()
                .context("retained target lacks colocated placement")?;
            validate_colocated_scope(meta, &target_account, &binding.pending)?;
            ensure!(
                binding.accepts_launch(
                    &target.identity.provider,
                    &meta.id,
                    &target_account,
                    &meta.cwd
                ),
                "retained colocated binding mismatch"
            );
            target.binding = Some(value);
            return Ok(());
        }
        // A caller's finalized record is not proof of Machine attestation.
        let record = crate::execution_environment::ExecutionBinding::from_record(
            target
                .binding
                .clone()
                .context("direct-native advance requires workspace intent")?,
        );
        let pending = record
            .colocated_pending()
            .or_else(|| record.colocated().map(|binding| binding.pending))
            .context("invalid direct-native workspace intent")?;
        validate_colocated_scope(meta, &target_account, &pending)?;
        let binding = self
            .machine
            .attest_existing_colocated(&meta.machine_id, pending, meta.cwd.clone(), true)
            .await
            .map_err(anyhow::Error::msg)?;
        validate_colocated_scope(meta, &target_account, &binding.pending)?;
        ensure!(
            binding.accepts_launch(
                &target.identity.provider,
                &meta.id,
                &target_account,
                &meta.cwd
            ),
            "colocated advance receipt mismatch"
        );
        target.binding = Some(serde_json::to_value(binding)?);
        Ok(())
    }

    /// Re-enter using the original operation ID after disconnect or restart.
    /// A failed await keeps the Hub reservation; only a terminal durable
    /// phase releases it. A read-only Machine query is never abort authority.
    pub async fn drive(
        &self,
        session: &str,
        operation: &str,
        action: AgentAdvanceAction,
    ) -> Result<AgentAdvanceResult> {
        let gate = self.hub.agent_advance_gate(session);
        let _guard = gate.lock().await;
        self.hub
            .ensure_resident(session, "session_agent_advance")
            .await?;
        let mut record = self.store.load_agent_advance(session, operation).await?;
        let meta = if let Some(record) = &record {
            if !matches!(record.phase.as_str(), "committed" | "aborted") {
                self.hub
                    .restore_agent_advance_reservations(vec![(session.into(), operation.into())])?;
            }
            self.hub
                .session_info(session)
                .context("session unavailable")?
                .meta
        } else {
            self.supervisor
                .reserve_session_agent_advance(session, operation)
                .map_err(anyhow::Error::msg)?
        };
        if let (Some(record), AgentAdvanceAction::Begin { target, .. }) = (&record, &action) {
            ensure!(
                record.target.identity == target.identity,
                "advance operation reused with another target"
            );
        }
        let abort = matches!(action, AgentAdvanceAction::Abort);
        if record.is_none() {
            let AgentAdvanceAction::Begin {
                mut target,
                execution_jsonrpc,
            } = action
            else {
                self.hub.release_agent_advance(session, operation);
                anyhow::bail!("advance plan not found");
            };
            let plan = async {
                ensure!(
                    self.machine
                        .machine_supports(&meta.machine_id, DIRECT_ERA_FENCE_PROTOCOL_VERSION),
                    "machine_runtime_upgrade_required"
                );
                self.prepare_target(&meta, &mut target, execution_jsonrpc)
                    .await?;
                flush(self.hub, session).await?;
                let from = reference(&meta);
                let key = SessionAgentKey::new(session, from.agent_no);
                self.store
                    .plan_agent_advance_target(&key, operation, &from, &target)
                    .await
            }
            .await;
            if let Err(error) = plan {
                // The store transaction might have committed before its
                // response failed. Preserve the reservation if it did.
                if self
                    .store
                    .load_agent_advance(session, operation)
                    .await
                    .is_ok_and(|row| row.is_none())
                {
                    self.hub.release_agent_advance(session, operation);
                }
                return Err(error);
            }
            record = self.store.load_agent_advance(session, operation).await?;
        }
        let record = record.context("advance plan disappeared")?;
        let result = self
            .resume(session, operation, &meta.machine_id, record, abort)
            .await?;
        self.hub.release_agent_advance(session, operation);
        Ok(result)
    }

    /// A Machine rolled back below the era fence never receives an advance;
    /// the plan then stays abortable (req-sg1a07).
    async fn leave_planned(
        &self,
        key: &SessionAgentKey,
        operation: &str,
        machine: &str,
        abort: bool,
    ) -> Result<()> {
        ensure!(
            abort
                || self
                    .machine
                    .machine_supports(machine, DIRECT_ERA_FENCE_PROTOCOL_VERSION),
            "machine_runtime_upgrade_required"
        );
        let phase = if abort { "aborted" } else { "stop_requested" };
        self.store
            .phase_agent_advance(key, operation, "planned", phase, None)
            .await
    }

    async fn resume(
        &self,
        session: &str,
        operation: &str,
        machine: &str,
        mut record: AdvanceRecord,
        abort: bool,
    ) -> Result<AgentAdvanceResult> {
        let key = SessionAgentKey::new(session, record.from.agent_no);
        loop {
            match record.phase.as_str() {
                "planned" => self.leave_planned(&key, operation, machine, abort).await?,
                "stop_requested" if abort => {
                    self.store
                        .phase_agent_advance(
                            &key,
                            operation,
                            "stop_requested",
                            "abort_requested",
                            None,
                        )
                        .await?;
                }
                "stop_requested" | "abort_requested" => {
                    let request = if record.phase == "stop_requested" {
                        AgentRequest::Advance {
                            session_id: session.into(),
                            operation_id: operation.into(),
                            from: wire(&record.from)?,
                            to: wire(&record.target.identity)?,
                        }
                    } else {
                        AgentRequest::Abort {
                            session_id: session.into(),
                            operation_id: operation.into(),
                        }
                    };
                    let response = self
                        .machine
                        .session_agent_request(machine, request)
                        .await
                        .map_err(anyhow::Error::msg)?;
                    match response {
                        Outcome::Advanced { receipt } | Outcome::AlreadyAdvanced { receipt } => {
                            self.store
                                .record_machine_agent_advance(
                                    &key,
                                    operation,
                                    &record.phase,
                                    &receipt,
                                )
                                .await?;
                        }
                        Outcome::Aborted if record.phase == "abort_requested" => {
                            self.store
                                .phase_agent_advance(
                                    &key,
                                    operation,
                                    "abort_requested",
                                    "aborted",
                                    None,
                                )
                                .await?;
                        }
                        Outcome::Refused {
                            pre_effect: true, ..
                        } if record.phase == "stop_requested" => {
                            self.store
                                .phase_agent_advance(
                                    &key,
                                    operation,
                                    "stop_requested",
                                    "abort_requested",
                                    None,
                                )
                                .await?;
                        }
                        other => anyhow::bail!("advance Machine outcome unresolved: {other:?}"),
                    }
                }
                "machine_advanced" => {
                    flush(self.hub, session).await?;
                    self.store
                        .commit_agent_advance(&key, operation, &record.target)
                        .await?;
                }
                "committed" => {
                    self.install_commit(session, &record).await?;
                    return Ok(AgentAdvanceResult::Committed);
                }
                "aborted" => return Ok(AgentAdvanceResult::Aborted),
                phase => anyhow::bail!("invalid advance phase {phase}"),
            }
            record = self
                .store
                .load_agent_advance(session, operation)
                .await?
                .context("advance record disappeared")?;
        }
    }

    async fn install_commit(&self, session: &str, record: &AdvanceRecord) -> Result<()> {
        if self
            .hub
            .session_info(session)
            .is_some_and(|info| info.meta.active_agent_no == record.target.identity.agent_no)
        {
            return Ok(());
        }
        let row = self
            .store
            .load_restore_index()
            .await?
            .into_iter()
            .find(|row| row.meta.id == session)
            .context("committed advance session missing")?;
        ensure!(
            row.meta.active_agent_no == record.target.identity.agent_no,
            "committed advance target changed"
        );
        let tail = self
            .store
            .load_restore_tail(session, row.event_count)
            .await?;
        let marker = tail.events.into_iter().rev().find(|event| {
            matches!(&event.event, crate::core::Event::Update { update }
                if update["sessionUpdate"].as_str() == Some(crate::context_rollover::AGENT_SWITCH_UPDATE)
                    && update["toAgent"].as_u64() == Some(u64::from(record.target.identity.agent_no)))
        }).context("committed advance marker missing")?;
        self.hub
            .apply_committed_agent_advance(record.from.agent_no, row, marker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{RestoredSession, Status};
    use crate::machine_protocol::{MachineCommand, MachineEvent};
    use crate::supervisor::Supervisor;
    use std::path::Path;
    use tokio::sync::mpsc;

    async fn store_at(root: &Path) -> Store {
        let db = format!("sqlite://{}", root.join("advance.db").display());
        let store = Store::connect(&db, root.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        store
    }

    async fn seed(store: &Store) {
        let mut meta = crate::store::fixtures::session("fixture");
        meta.status = Status::Exited;
        store.insert_session(&meta).await.unwrap();
        store
            .update_agent_session_id("fixture", Some("native-one"))
            .await
            .unwrap();
    }

    async fn restored(store: &Store, root: &Path) -> (Hub, Supervisor) {
        let mut rows = store.load_restore_index().await.unwrap();
        let row = rows.pop().unwrap();
        let tail = store
            .load_restore_tail(&row.meta.id, row.event_count)
            .await
            .unwrap();
        let hub = Hub::new();
        hub.restore_agent_advance_reservations(store.pending_agent_advances().await.unwrap())
            .unwrap();
        hub.restore_reconciling_runtime(vec![RestoredSession {
            meta: row.meta,
            log: tail.events,
            reached_start: tail.reached_start,
            event_count: row.event_count,
            next_seq: row.next_seq,
            queue: row.queue,
            drafts: row.drafts,
            config_options: row.config_options,
            config_preferences: row.config_preferences,
            mobile_review_state: row.mobile_review_state,
            folder_id: row.folder_id,
            last_event_at_ms: row.last_event_at_ms,
        }]);
        let runtime = super::super::RemoteRuntime::for_test(hub.clone(), vec![]);
        let router = crate::runtime_router::RuntimeRouter::new();
        router.install("hawk".into(), runtime);
        let supervisor = Supervisor::new(hub.clone(), root.to_path_buf(), 0, router);
        (hub, supervisor)
    }

    fn target() -> Target {
        Target {
            identity: AgentRef {
                agent_no: 2,
                provider: "claude-code".into(),
                provider_account_id: "default".into(),
            },
            version: "fixture".into(),
            digest: "fixture-digest".into(),
            auth_generation: None,
            behavior: None,
            preferences: serde_json::json!({}),
            binding: None,
            native: None,
        }
    }

    fn begin() -> AgentAdvanceAction {
        AgentAdvanceAction::Begin {
            target: Box::new(target()),
            execution_jsonrpc: false,
        }
    }

    fn install(
        control: &MachineControl,
    ) -> (
        crate::machine_control::ConnectionToken,
        mpsc::UnboundedReceiver<MachineCommand>,
    ) {
        install_at(control, DIRECT_ERA_FENCE_PROTOCOL_VERSION)
    }

    fn install_at(
        control: &MachineControl,
        protocol: u16,
    ) -> (
        crate::machine_control::ConnectionToken,
        mpsc::UnboundedReceiver<MachineCommand>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            control.install("hawk".into(), "machine-fixture".into(), false, protocol, tx),
            rx,
        )
    }

    fn advance_receipt(command: MachineCommand) -> (String, session_agents::AdvanceReceipt) {
        let MachineCommand::AdvanceSessionAgent {
            request_id,
            session_id,
            operation_id,
            from,
            to,
        } = command
        else {
            panic!("expected advance command");
        };
        assert_eq!(session_id, "fixture");
        (
            request_id,
            session_agents::AdvanceReceipt {
                operation_id,
                from,
                to,
                from_exit: session_agents::ExitProof {
                    tree_exited: true,
                    stops_settled: true,
                    admission_released: true,
                },
            },
        )
    }

    fn reply(
        control: &MachineControl,
        connection: &crate::machine_control::ConnectionToken,
        request_id: String,
        outcome: Outcome,
    ) {
        control.record_remote(
            connection,
            MachineEvent::AdapterResponse {
                request_id,
                accepted: true,
                payload: Some(serde_json::to_value(outcome).unwrap()),
                detail: None,
                refusal: None,
            },
        );
    }

    #[tokio::test]
    async fn harness_advances_a_dormant_session_end_to_end() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        let machine = MachineControl::default();
        let (connection, mut commands) = install(&machine);
        let driver = AgentAdvanceDriver {
            hub: &hub,
            supervisor: &supervisor,
            store: &store,
            machine: &machine,
        };
        let (result, ()) = tokio::join!(driver.drive("fixture", "op", begin()), async {
            let (id, receipt) = advance_receipt(commands.recv().await.unwrap());
            assert_eq!(
                store
                    .load_agent_advance("fixture", "op")
                    .await
                    .unwrap()
                    .unwrap()
                    .phase,
                "stop_requested"
            );
            assert!(hub.agent_advance_reserved("fixture"));
            reply(&machine, &connection, id, Outcome::Advanced { receipt });
        });
        assert_eq!(result.unwrap(), AgentAdvanceResult::Committed);
        assert_eq!(hub.session_info("fixture").unwrap().meta.active_agent_no, 2);
        assert_eq!(
            store.load_restore_index().await.unwrap()[0]
                .meta
                .active_agent_no,
            2
        );
        assert!(!hub.agent_advance_reserved("fixture"));
        let log = hub.snapshot("fixture").unwrap().0;
        assert!(log.iter().any(|entry| matches!(&entry.event, crate::core::Event::Update { update } if update["sessionUpdate"] == crate::context_rollover::AGENT_SWITCH_UPDATE)));
        assert_eq!(
            driver
                .drive("fixture", "op", AgentAdvanceAction::Resume)
                .await
                .unwrap(),
            AgentAdvanceResult::Committed
        );
    }

    #[tokio::test]
    async fn advance_and_execution_maintenance_reservations_exclude_each_other() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        let maintenance = hub.reserve_execution_maintenance("fixture").unwrap();
        assert!(
            supervisor
                .reserve_session_agent_advance("fixture", "op")
                .is_err()
        );
        drop(maintenance);
        supervisor
            .reserve_session_agent_advance("fixture", "op")
            .unwrap();
        assert!(hub.reserve_execution_maintenance("fixture").is_err());
        hub.release_agent_advance("fixture", "op");
        assert!(hub.reserve_execution_maintenance("fixture").is_ok());
    }

    #[tokio::test]
    async fn reserved_retiring_agent_cannot_project_even_before_commit() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        assert!(hub.matches_runtime_agent("fixture", None));
        supervisor
            .reserve_session_agent_advance("fixture", "op")
            .unwrap();
        assert!(!hub.matches_runtime_agent("fixture", None));
        assert!(!hub.matches_runtime_agent("fixture", Some(2)));
        hub.release_agent_advance("fixture", "op");
        assert!(hub.matches_runtime_agent("fixture", None));
    }

    #[tokio::test]
    async fn restart_at_durable_recovery_intent_refuses_agent_advance() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        let mut meta = crate::store::fixtures::session("fixture");
        meta.status = Status::Exited;
        let recovery = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "recover-fixture".into(),
            previous: crate::execution_environment::fixture().decode().unwrap(),
        };
        meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(recovery).unwrap(),
        ));
        store.insert_session(&meta).await.unwrap();
        drop(store);
        let store = store_at(root.path()).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        assert!(
            hub.session_info("fixture")
                .unwrap()
                .meta
                .execution_binding
                .unwrap()
                .recovery()
                .is_some()
        );
        assert!(
            supervisor
                .reserve_session_agent_advance("fixture", "switch")
                .is_err()
        );
        let from = reference(&hub.session_info("fixture").unwrap().meta);
        let key = SessionAgentKey::new("fixture", from.agent_no);
        assert!(
            store
                .plan_agent_advance(&key, "switch", &from, &target().identity)
                .await
                .unwrap_err()
                .to_string()
                .contains("unresolved execution placement")
        );

        let machine = MachineControl::default();
        let driver = AgentAdvanceDriver {
            hub: &hub,
            supervisor: &supervisor,
            store: &store,
            machine: &machine,
        };
        assert!(
            driver
                .prepare_target(
                    &hub.session_info("fixture").unwrap().meta,
                    &mut target(),
                    true
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn first_direct_native_target_requires_machine_attestation() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        let machine = MachineControl::default();
        let driver = AgentAdvanceDriver {
            hub: &hub,
            supervisor: &supervisor,
            store: &store,
            machine: &machine,
        };
        let mut target = target();
        target.identity.provider = "antigravity".into();
        target.identity.provider_account_id = uuid::Uuid::new_v4().to_string();
        assert!(
            driver
                .prepare_target(
                    &hub.session_info("fixture").unwrap().meta,
                    &mut target,
                    false
                )
                .await
                .is_err()
        );
        let mut meta = hub.session_info("fixture").unwrap().meta;
        meta.cwd = "/worktrees/fixture".into();
        meta.workspace_id = Some("workspace".into());
        meta.workspace_source_path = Some("/source".into());
        let pending = crate::execution_environment::ColocatedPendingV1 {
            schema: crate::execution_environment::EXECUTION_BINDING_SCHEMA,
            phase: crate::execution_environment::COLOCATED_PENDING_PHASE.into(),
            preparation_id: "prep".into(),
            session_id: meta.id.clone(),
            machine_id: meta.machine_id.clone(),
            workspace_id: "workspace".into(),
            source_path: "/source".into(),
            account_id: target.identity.provider_account_id.parse().unwrap(),
            base_session_id: None,
            include_uncommitted: None,
        };
        let binding = pending
            .finalize(
                crate::execution_environment::WorkspaceLocation {
                    id: "workspace".into(),
                    worktree_id: meta.id.clone(),
                    source_path: "/source".into(),
                    cwd: meta.cwd.clone(),
                },
                "incarnation".into(),
            )
            .unwrap();
        target.binding = Some(serde_json::to_value(binding).unwrap());
        // Structural success used to bypass Machine attestation.
        assert!(
            driver
                .prepare_target(&meta, &mut target, false)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn nonterminal_advance_reservation_restores_before_dormancy_admission() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, _) = restored(&store, root.path()).await;
        let from = reference(&hub.session_info("fixture").unwrap().meta);
        let key = SessionAgentKey::new("fixture", from.agent_no);
        store
            .plan_agent_advance_target(&key, "op", &from, &target())
            .await
            .unwrap();
        store
            .phase_agent_advance(&key, "op", "planned", "stop_requested", None)
            .await
            .unwrap();
        let (restored, supervisor) = restored(&store, root.path()).await;
        assert!(restored.agent_advance_reserved("fixture"));
        assert!(
            supervisor
                .reserve_session_agent_advance("fixture", "other")
                .is_err()
        );
        assert!(
            restored
                .restore_agent_advance_reservations(vec![("fixture".into(), "other".into())])
                .is_err()
        );
    }

    #[tokio::test]
    async fn advance_recovers_after_disconnect_and_either_restart() {
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        let machine = MachineControl::default();
        let (_connection, mut commands) = install(&machine);
        let driver = AgentAdvanceDriver {
            hub: &hub,
            supervisor: &supervisor,
            store: &store,
            machine: &machine,
        };
        let receipt_path = root.path().join("machine-receipt.json");
        let (result, ()) = tokio::join!(driver.drive("fixture", "op", begin()), async {
            let (_, receipt) = advance_receipt(commands.recv().await.unwrap());
            std::fs::write(&receipt_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
            machine.disconnect("hawk");
        });
        assert!(result.is_err());
        assert_eq!(
            store
                .load_agent_advance("fixture", "op")
                .await
                .unwrap()
                .unwrap()
                .phase,
            "stop_requested"
        );
        assert!(hub.agent_advance_reserved("fixture"));
        drop(supervisor);
        drop(hub);
        drop(store);

        // The restarted Controller has only durable plan and the restarted
        // Machine has only its receipt. Abort must converge forward when the
        // first response was lost after Machine commit.
        let store = store_at(root.path()).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        assert!(hub.agent_advance_reserved("fixture"));
        hub.set_status("fixture", Status::Running, None);
        let machine = MachineControl::default();
        let (connection, mut commands) = install(&machine);
        let driver = AgentAdvanceDriver {
            hub: &hub,
            supervisor: &supervisor,
            store: &store,
            machine: &machine,
        };
        let (result, ()) = tokio::join!(
            driver.drive("fixture", "op", AgentAdvanceAction::Abort),
            async {
                let MachineCommand::AbortSessionAgentAdvance {
                    request_id,
                    session_id,
                    operation_id,
                } = commands.recv().await.unwrap()
                else {
                    panic!("expected durable abort");
                };
                assert_eq!(
                    (session_id.as_str(), operation_id.as_str()),
                    ("fixture", "op")
                );
                let receipt =
                    serde_json::from_slice(&std::fs::read(receipt_path).unwrap()).unwrap();
                reply(
                    &machine,
                    &connection,
                    request_id,
                    Outcome::AlreadyAdvanced { receipt },
                );
            }
        );
        assert_eq!(result.unwrap(), AgentAdvanceResult::Committed);
        assert_eq!(hub.session_info("fixture").unwrap().meta.active_agent_no, 2);
        let row = store
            .load_agent_advance("fixture", "op")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.phase, "committed");
        assert!(row.receipt.unwrap().get("machine_receipt").is_some());
    }

    async fn phase(store: &Store, operation: &str) -> String {
        store
            .load_agent_advance("fixture", operation)
            .await
            .unwrap()
            .unwrap()
            .phase
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)] // One scenario walks every phase below the fence.
    async fn advance_is_neither_planned_nor_resumed_below_the_direct_era_fence_protocol() {
        use crate::machine_protocol::SESSION_AGENTS_PROTOCOL_VERSION;
        let root = tempfile::tempdir().unwrap();
        let store = store_at(root.path()).await;
        seed(&store).await;
        let (hub, supervisor) = restored(&store, root.path()).await;
        let machine = MachineControl::default();
        let (connection, mut commands) = install_at(&machine, SESSION_AGENTS_PROTOCOL_VERSION);
        let driver = AgentAdvanceDriver {
            hub: &hub,
            supervisor: &supervisor,
            store: &store,
            machine: &machine,
        };
        // A new plan is refused before anything is persisted or sent.
        let error = driver.drive("fixture", "new", begin()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("machine_runtime_upgrade_required")
        );
        assert!(
            store
                .load_agent_advance("fixture", "new")
                .await
                .unwrap()
                .is_none()
        );
        assert!(!hub.agent_advance_reserved("fixture"));
        assert!(commands.try_recv().is_err());

        // A durable plan is not moved to stop_requested and stays abortable.
        let from = reference(&hub.session_info("fixture").unwrap().meta);
        let key = SessionAgentKey::new("fixture", from.agent_no);
        store
            .plan_agent_advance_target(&key, "planned", &from, &target())
            .await
            .unwrap();
        let error = driver
            .drive("fixture", "planned", AgentAdvanceAction::Resume)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("machine_runtime_upgrade_required")
        );
        assert_eq!(phase(&store, "planned").await, "planned");
        assert!(commands.try_recv().is_err());
        assert_eq!(
            driver
                .drive("fixture", "planned", AgentAdvanceAction::Abort)
                .await
                .unwrap(),
            AgentAdvanceResult::Aborted
        );
        assert_eq!(phase(&store, "planned").await, "aborted");

        // An already requested stop is never resent as an advance; it
        // recovers through abort, and read-only queries still reach protocol 73.
        for (operation, answer) in [("requested", "aborted"), ("raced", "advanced")] {
            store
                .plan_agent_advance_target(&key, operation, &from, &target())
                .await
                .unwrap();
            store
                .phase_agent_advance(&key, operation, "planned", "stop_requested", None)
                .await
                .unwrap();
            assert!(
                driver
                    .drive("fixture", operation, AgentAdvanceAction::Resume)
                    .await
                    .is_err()
            );
            assert_eq!(phase(&store, operation).await, "stop_requested");
            assert!(commands.try_recv().is_err());
            let (result, ()) = tokio::join!(
                driver.drive("fixture", operation, AgentAdvanceAction::Abort),
                async {
                    let MachineCommand::AbortSessionAgentAdvance {
                        request_id,
                        operation_id,
                        ..
                    } = commands.recv().await.unwrap()
                    else {
                        panic!("expected durable abort");
                    };
                    assert_eq!(operation_id, operation);
                    let outcome = if answer == "aborted" {
                        Outcome::Aborted
                    } else {
                        Outcome::AlreadyAdvanced {
                            receipt: session_agents::AdvanceReceipt {
                                operation_id,
                                from: wire(&from).unwrap(),
                                to: wire(&target().identity).unwrap(),
                                from_exit: session_agents::ExitProof {
                                    tree_exited: true,
                                    stops_settled: true,
                                    admission_released: true,
                                },
                            },
                        }
                    };
                    reply(&machine, &connection, request_id, outcome);
                }
            );
            let expected = if answer == "aborted" {
                AgentAdvanceResult::Aborted
            } else {
                AgentAdvanceResult::Committed
            };
            assert_eq!(result.unwrap(), expected);
        }
        let (query, ()) = tokio::join!(
            machine.session_agent_request(
                "hawk",
                crate::machine_control::AgentRequest::Query {
                    session_id: "fixture".into(),
                },
            ),
            async {
                let MachineCommand::QuerySessionAgent { request_id, .. } =
                    commands.recv().await.unwrap()
                else {
                    panic!("expected read-only query");
                };
                reply(
                    &machine,
                    &connection,
                    request_id,
                    Outcome::Observed {
                        journal: session_agents::Journal::empty("fixture".into()),
                    },
                );
            }
        );
        assert!(matches!(query.unwrap(), Outcome::Observed { .. }));
    }
}
