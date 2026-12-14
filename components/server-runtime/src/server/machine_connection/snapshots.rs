//! Machine inventory projection and caller-specific read admission.
use super::*;

/// Annotates reported components with their live lease counts, any Plugin
/// that supersedes them, and the update the signed manifest offers.
fn annotate_components(
    components: &mut [crate::machine_protocol::ComponentInventory],
    open_sessions: u32,
    provider_sessions: Option<&HashMap<String, u64>>,
    plugins: &[crate::machine_protocol::PluginInventory],
    desired: &crate::machine_convergence::DesiredComponents,
    checked_at_ms: i64,
) {
    for component in components {
        if matches!(
            component.id.kind,
            crate::machine_protocol::ComponentKind::AcpRuntime
                | crate::machine_protocol::ComponentKind::ProviderAdapter
                | crate::machine_protocol::ComponentKind::ProviderCli
        ) {
            component.active_leases = match component.id.kind {
                crate::machine_protocol::ComponentKind::ProviderAdapter
                | crate::machine_protocol::ComponentKind::ProviderCli => {
                    let slot = component.id.slot.as_str();
                    let occupants = crate::plugin_runtime_args::occupancy_provider_ids(slot);
                    if occupants.is_empty() {
                        provider_sessions
                            .and_then(|providers| providers.get(slot))
                            .copied()
                            .unwrap_or(0)
                    } else {
                        occupants.iter().fold(0, |total, provider| {
                            total.saturating_add(
                                provider_sessions
                                    .and_then(|providers| providers.get(*provider))
                                    .copied()
                                    .unwrap_or(0),
                            )
                        })
                    }
                }
                _ => u64::from(open_sessions),
            };
        }
        component.superseded_by = superseding_plugin(&component.id, plugins);
        if let Some(desired) = desired.find(&component.id) {
            let available = component.state != crate::machine_protocol::ComponentState::Active
                || !component.digest.eq_ignore_ascii_case(&desired.digest);
            component.update = Some(crate::machine_protocol::ComponentUpdate {
                latest_version: desired.version.clone(),
                available,
                source: "signed Matrix manifest".to_owned(),
                checked_at_ms,
                installable: available,
            });
        }
    }
}

type MachineSessionLoad = (u32, u32, HashMap<String, u64>);

impl MachineSnapshots {
    pub fn visible_workspace_count(&self, keys: &[String]) -> usize {
        let hidden = self.service_config.get(&PROJECTS_PICKER_HIDDEN);
        keys.iter()
            .filter(|id| !hidden.iter().any(|p| picker_hidden::matches(id, p)))
            .count()
    }

    pub async fn load(&self) -> anyhow::Result<Vec<crate::machine_protocol::MachineSummary>> {
        self.load_with_picker_hidden(&self.service_config.get(&PROJECTS_PICKER_HIDDEN))
            .await
    }

    async fn load_with_picker_hidden(
        &self,
        picker_hidden: &[String],
    ) -> anyhow::Result<Vec<crate::machine_protocol::MachineSummary>> {
        self.load_with_reads(
            picker_hidden,
            self.store.as_ref().map(Store::primary_control_reads),
        )
        .await
    }

    async fn load_with_reads(
        &self,
        picker_hidden: &[String],
        reads: Option<crate::store::ControlReads<'_>>,
    ) -> anyhow::Result<Vec<crate::machine_protocol::MachineSummary>> {
        let Some(reads) = reads else {
            return Ok(Vec::new());
        };
        let machines = reads.list_machines().await?;
        let session_loads = self.session_loads();
        let checked_at_ms = now_ms();
        let desired = self.desired_components.current();
        let frozen = self.convergence_freeze.is_frozen();
        let desired_plugins = self.desired_plugins.current();
        Ok(machines
            .into_iter()
            .filter(|machine| product_machine_is_visible(machine, self.product_auth_enabled))
            .map(|machine| {
                let inventory = &machine.inventory;
                let workspaces: Vec<_> =
                    inventory_field(inventory, "workspaces").unwrap_or_default();
                let workspace_revision = inventory
                    .get("workspace_revision")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                let mut components: Vec<_> =
                    inventory_field(inventory, "components").unwrap_or_default();
                let plugins: Vec<_> = if inventory.get("plugins").is_some() {
                    inventory_field(inventory, "plugins")
                } else {
                    inventory_field(inventory, "providers")
                }
                .unwrap_or_default();
                let capacity: crate::machine_protocol::MachineCapacity =
                    inventory_field(inventory, "capacity").unwrap_or_default();
                let (open_sessions, active_sessions, provider_sessions) = session_loads
                    .get(&machine.id)
                    .map_or((0, 0, None), |(open, live, providers)| {
                        (*open, *live, Some(providers))
                    });
                let local = machine.connection_mode == "local";
                annotate_components(
                    &mut components,
                    open_sessions,
                    provider_sessions,
                    &plugins,
                    &desired,
                    checked_at_ms,
                );
                let pending_updates: Vec<crate::machine_protocol::ComponentId> = desired
                    .iter()
                    .filter(|desired| {
                        !components.iter().any(|current| {
                            current.id == desired.id
                                && current.digest.eq_ignore_ascii_case(&desired.digest)
                                && current.state == crate::machine_protocol::ComponentState::Active
                        })
                    })
                    .map(|desired| desired.id.clone())
                    .collect();
                let automatic_update_pending = desired.iter().any(|component| {
                    component.automatic && pending_updates.contains(&component.id)
                });
                let connected = self.runtime_router.connected(&machine.id);
                // Projects belong to the execution target; an AI-only Machine
                // can accept Remote sessions with an empty project registry.
                // A full Machine stays schedulable while a create can free a
                // slot by hibernating an idle session, as the create does.
                let schedulable = connected
                    && !capacity.draining
                    && (active_sessions < capacity.max_sessions
                        || session_reclaim::reclaimable(
                            session_maintenance::policy(
                                &self.hub,
                                &self.service_config,
                                &machine.id,
                            )
                            .reclaim_on_capacity
                                == Some(true),
                            self.service_config
                                .get(&crate::config::schema::SESSIONS_RECLAIM_MIN_IDLE),
                            &session_reclaim::candidates_in(
                                &self.hub,
                                &self.runtime_router,
                                &machine.id,
                            ),
                        ));
                let health = project_machine_health(
                    &machine.status,
                    connected,
                    self.machine_control.connection_age(&machine.id),
                    automatic_update_pending,
                    checked_at_ms,
                    machine.last_seen_at_ms,
                );
                let machine_id = machine.id.clone();
                let mut summary = crate::machine_protocol::MachineSummary {
                    local,
                    connected,
                    schedulable,
                    health,
                    id: machine.id,
                    display_name: machine.display_name,
                    platform: machine.platform,
                    architecture: machine.architecture,
                    status: machine.status,
                    fingerprint: machine.fingerprint,
                    picker_hidden_workspaces: picker_hidden::matching_ids(
                        &workspaces,
                        picker_hidden,
                    ),
                    workspaces,
                    workspace_revision,
                    workspace_owner: inventory_field(inventory, "workspace_owner"),
                    components,
                    plugins,
                    provider_contracts: inventory_field(inventory, "provider_contracts"),
                    plugin_contracts: inventory_field(inventory, "plugin_contracts"),
                    capacity,
                    active_sessions,
                    resources: self.machine_control.host_resources(&machine_id),
                    capabilities: self.machine_capabilities(&machine_id),
                    pending_updates,
                    convergence: Vec::new(),
                    plugin_lifecycle: if desired_plugins.value.manages(&machine_id) {
                        crate::machine_protocol::PluginLifecycleOwner::Managed
                    } else {
                        crate::machine_protocol::PluginLifecycleOwner::Manual
                    },
                };
                summary.convergence = crate::machine_convergence::plan_machine(
                    &summary,
                    &desired,
                    &self.component_convergence.attempts(&machine_id),
                    frozen,
                    checked_at_ms,
                )
                .reported;
                summary
            })
            .collect())
    }

    fn session_loads(&self) -> HashMap<String, MachineSessionLoad> {
        // (open sessions, sessions holding a worker slot, open sessions per
        // Provider). Component occupancy keeps counting every open session;
        // capacity counts only live Agent processes.
        let mut session_loads: HashMap<String, MachineSessionLoad> = HashMap::new();
        for session in self
            .hub
            .session_list()
            .into_iter()
            .filter(|session| session.status != crate::agent_model::Status::Exited)
        {
            let live = holds_worker_slot(&self.runtime_router, &session);
            let (open_sessions, live_sessions, providers) = session_loads
                .entry(session.machine_id)
                .or_insert_with(|| (0, 0, HashMap::new()));
            *open_sessions = open_sessions.saturating_add(1);
            if live {
                *live_sessions = live_sessions.saturating_add(1);
            }
            let provider_sessions = providers.entry(session.provider).or_default();
            *provider_sessions = provider_sessions.saturating_add(1);
        }
        session_loads
    }

    fn machine_capabilities(
        &self,
        machine_id: &str,
    ) -> crate::machine_protocol::MachineCapabilities {
        crate::machine_protocol::MachineCapabilities {
            hibernation: self.machine_control.machine_supports(
                machine_id,
                crate::machine_protocol::SESSION_HIBERNATION_PROTOCOL_VERSION,
            ),
            native_fork: self.machine_control.machine_supports(
                machine_id,
                crate::machine_protocol::NATIVE_FORK_PROTOCOL_VERSION,
            ),
            fork_workspace_mode: self.machine_control.machine_supports(
                machine_id,
                crate::machine_protocol::FORK_WORKSPACE_MODE_PROTOCOL_VERSION,
            ),
        }
    }

    pub async fn connect_message(&self) -> anyhow::Result<Outbound> {
        let revision = self.revision.load(Ordering::Acquire);
        Ok(Outbound::Machines {
            revision,
            machines: self
                .load_with_reads(
                    &self.service_config.get(&PROJECTS_PICKER_HIDDEN),
                    self.store.as_ref().map(Store::control_reads),
                )
                .await?,
            resync: true,
        })
    }

    pub async fn publish(&self) {
        let _ = self.try_publish().await;
    }

    /// Return the rule that actually reached the broadcast.
    pub(super) async fn try_publish(&self) -> Option<Vec<String>> {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let picker_hidden = self.service_config.get(&PROJECTS_PICKER_HIDDEN);
        match self.load_with_picker_hidden(&picker_hidden).await {
            Ok(machines) => {
                self.hub.broadcast_machines(revision, machines);
                Some(picker_hidden)
            }
            Err(error) => {
                tracing::warn!(%error, revision, "publishing Machine snapshot");
                None
            }
        }
    }
}

fn inventory_field<T: serde::de::DeserializeOwned>(
    inventory: &serde_json::Value,
    key: &str,
) -> Option<T> {
    inventory
        .get(key)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
}
