//! Replies belong only to the authenticated connection that received the request.
use super::Machines;
use axum::http::StatusCode;
use machine_wire::{MachineCommand as Cmd, MachineEvent as Event, MachineHello, PluginInventory};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct Inventory {
    observation: Value,
    platform: Value,
    /// The newest reading of the load. It comes every 20 seconds and is kept
    /// nowhere else.
    load: Value,
    plugins: Vec<PluginInventory>,
    pending: BTreeMap<String, oneshot::Sender<Event>>,
}

impl Inventory {
    pub(super) fn from_hello(h: &MachineHello) -> Self {
        Self {
            observation: json!({"name":h.display_name,"capacity":h.capacity,"workspaces":h.workspaces.iter().map(|w|json!({"id":w.id,"display_name":w.display_name})).collect::<Vec<_>>()}),
            platform: json!({"platform":h.platform,"architecture":h.arch,"plugin_contracts":h.plugin_contracts}),
            load: Value::Null,
            plugins: h.plugins.clone(),
            pending: BTreeMap::new(),
        }
    }
    pub(super) fn plugins(&self) -> &[PluginInventory] {
        &self.plugins
    }
    pub(super) fn receive(&mut self, event: &Event) -> bool {
        let id = match event {
            Event::PluginInventory { plugins, .. } => {
                self.plugins.clone_from(plugins);
                return false;
            }
            Event::HostResources {
                resources,
                observed_at_ms,
            } => {
                self.load = json!(resources);
                self.load["observed_at_ms"] = json!(observed_at_ms);
                return true;
            }
            Event::PluginInstallationStep { request_id, .. }
            | Event::PluginInstallationTarget { request_id, .. }
            | Event::PluginUninstallStep { request_id, .. } => request_id,
            _ => return false,
        };
        if let Some(wait) = self.pending.remove(id) {
            let _ = wait.send(event.clone());
        }
        true
    }
}

impl Machines {
    pub(in crate::host) fn extension_machines(&self) -> Vec<String> {
        self.peers.keys().cloned().collect()
    }

    /// What each Machine reported last, also of one that is away now. `None`
    /// says that it has not connected since this service started.
    pub fn components(&self) -> BTreeMap<String, Option<Vec<PluginInventory>>> {
        self.peers
            .iter()
            .map(|(machine, peer)| {
                let rows = peer.presence.lock().ok().and_then(|state| {
                    let seen = !state.extensions.observation.is_null();
                    seen.then(|| state.extensions.plugins.clone())
                });
                (machine.clone(), rows)
            })
            .collect()
    }

    pub fn extension_inventory(&self, id: &str) -> Option<(Value, Vec<PluginInventory>)> {
        let state = self.peers.get(id)?.presence.lock().ok()?;
        if state.away.is_some() || state.active.is_none() {
            return None;
        }
        let data = &state.extensions;
        Some((data.platform.clone(), data.plugins.clone()))
    }

    pub(in crate::host) async fn extension_exchange(
        &self,
        machine: &str,
        request_id: String,
        command: Cmd,
        limit: Duration,
        authorize: impl FnOnce(&Value) -> Result<Option<std::fs::File>, StatusCode> + Send + 'static,
    ) -> Result<Event, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let peer = self
            .peers
            .get(machine)
            .ok_or(StatusCode::NOT_FOUND)?
            .clone();
        let wait = tasks::blocking(move || {
            let mut state = peer.presence.lock().map_err(|_| unavailable)?;
            let conn = state.active.ok_or(unavailable)?;
            if state.away.is_some() {
                return Err(unavailable);
            }
            let Inventory {
                platform, pending, ..
            } = &mut state.extensions;
            pending.retain(|_, p| !p.is_closed());
            if pending.len() >= 16 || pending.contains_key(&request_id) {
                return Err(StatusCode::TOO_MANY_REQUESTS);
            }
            let (tx, rx) = oneshot::channel();
            let _guard = authorize(platform)?;
            peer.link
                .extension_step(conn, command)
                .map_err(|_| unavailable)?;
            pending.insert(request_id, tx);
            Ok(rx)
        })
        .await
        .map_err(|_| unavailable)??;
        clock::timeout(limit, wait)
            .await
            .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
            .map_err(|_| unavailable)
    }
}

pub(in crate::host) fn visible(plugins: Vec<PluginInventory>) -> Vec<PluginInventory> {
    plugins
        .into_iter()
        .filter(|p| p.plugin_kind.managed())
        .map(|mut p| {
            p.detail = None;
            p.auth_generation = None;
            p
        })
        .collect()
}

impl Machines {
    /// The public observations of the authenticated hello only. No challenge,
    /// workspace paths, account identities or free-form plugin diagnostics.
    pub fn observed_machines(&self) -> anyhow::Result<Vec<Value>> {
        self.peers.iter().map(|(id,peer)| {
            let used=peer.routes.iter().try_fold(0usize, |n,r| r.active_sessions().map(|v| n+v))?;
            let p=peer.presence.lock().unwrap();
            let data=&p.extensions;
            let connected=p.active.is_some() && p.away.is_none();
            let mut row=data.observation.clone();
            if row.is_null(){row=json!({"workspaces":[]});}
            row["plugins"]=Value::Array(data.plugins.iter().map(|v|json!({
                "plugin_id":v.plugin_id,"plugin_version":v.plugin_version,"plugin_kind":v.plugin_kind,
                "generation_digest":v.generation_digest,"state":v.state,"active_session_leases":v.active_session_leases
            })).collect());
            row["capabilities"]=data.platform.clone();
            if !data.platform.is_null() {
                // The link speaks one protocol, and that one has all three.
                row["capabilities"]["capabilities"]=json!({"hibernation":true,"native_fork":true,"fork_workspace_mode":true});
            }
            row["resources"]=data.load.clone();
            let (state,reason)=match (p.active.is_some(),connected) {
                (true,true)=>("ready","runtime_connected"),
                (true,false)=>("starting","runtime_starting"),
                _=>("offline","machine_offline"),
            };
            row["health"]=json!({"state":state,"reason":reason});
            row["active_sessions"]=json!(used);
            row["id"]=json!(id);
            row["connected"]=json!(connected);
            row["schedulable"]=json!(connected && row["capacity"]["draining"]==false && p.maximum.is_some_and(|n|used<n as usize));
            row["status"]=json!(if connected{"online"}else{"offline"});
            Ok(row)
        }).collect()
    }
}
